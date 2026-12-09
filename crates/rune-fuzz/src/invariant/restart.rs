use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{Violation, trunc};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DocKey {
    Draft { row: Option<i64> },
    File(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DocFacts {
    pub key: DocKey,
    pub content: String,
    pub disk: Option<String>,
    pub dirty: bool,
    pub undo_depth: usize,
    pub redo_depth: usize,
    pub history_loss_disclosed: bool,
}

impl DocFacts {
    pub fn history_excused(&self, disclosed: Disclosed) -> bool {
        self.history_loss_disclosed || disclosed.exit_failed || disclosed.store_unreachable()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Disclosed {
    pub exit_failed: bool,
    pub session_degraded: bool,
    pub recovery_degraded: bool,
}

impl Disclosed {
    fn store_unreachable(self) -> bool {
        self.session_degraded || self.recovery_degraded
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviousText {
    pub expected: String,
    pub one_undo_back: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundTrip {
    pub key: DocKey,
    pub before: String,
    pub reached_undo_floor: bool,
    pub reached_redo_start: bool,
    pub after: String,
    pub previous: Option<PreviousText>,
}

pub fn expects_previous_text(
    before: &[DocFacts],
    recovered: &DocFacts,
    disclosed: Disclosed,
) -> Option<String> {
    if !matches!(recovered.key, DocKey::File(_)) {
        return None;
    }
    let was = before.iter().find(|facts| facts.key == recovered.key)?;
    (!was.dirty && was.content != recovered.content && !recovered.history_excused(disclosed))
        .then(|| was.content.clone())
}

fn is_nonblank_draft(facts: &DocFacts) -> bool {
    matches!(facts.key, DocKey::Draft { .. }) && !rune_db::is_blank(&facts.content)
}

fn draft_texts(docs: &[DocFacts]) -> BTreeMap<&str, usize> {
    let mut counts = BTreeMap::new();
    for facts in docs.iter().filter(|facts| is_nonblank_draft(facts)) {
        *counts.entry(facts.content.as_str()).or_insert(0) += 1;
    }
    counts
}

fn surplus(more: &BTreeMap<&str, usize>, fewer: &BTreeMap<&str, usize>) -> Vec<String> {
    more.iter()
        .filter(|&(text, count)| fewer.get(text).copied().unwrap_or(0) < *count)
        .map(|(text, _)| trunc(text, 60))
        .collect()
}

fn known_drafts<'a>(groups: &[&'a [DocFacts]]) -> BTreeMap<&'a str, usize> {
    let mut counts = BTreeMap::new();
    for (text, count) in groups.iter().flat_map(|docs| draft_texts(docs)) {
        *counts.entry(text).or_insert(0) += count;
    }
    counts
}

pub fn restart_drafts(
    before: &[DocFacts],
    stranded: &[DocFacts],
    after: &[DocFacts],
    disclosed: Disclosed,
) -> Option<Violation> {
    let recovered = draft_texts(after);
    let resurrected = surplus(&recovered, &known_drafts(&[before, stranded]));
    let lost = match (disclosed.recovery_degraded, disclosed.session_degraded) {
        (true, _) => Vec::new(),
        (false, true) => surplus(&draft_texts(stranded), &recovered),
        (false, false) => surplus(&draft_texts(before), &recovered),
    };
    if resurrected.is_empty() && lost.is_empty() {
        return None;
    }
    Some(Violation::new(
        "RESTART-DRAFTS",
        format!(
            "after a restart the drafts differ from those open before it: \
             recovered but not open before (closed drafts resurrected?) {resurrected:?}; \
             open before but not recovered (or recovered with other text) {lost:?}"
        ),
    ))
}

fn describe(key: &DocKey) -> String {
    match key {
        DocKey::Draft { row: Some(row) } => format!("the untitled draft in recovery row {row}"),
        DocKey::Draft { row: None } => "an untitled draft".to_string(),
        DocKey::File(path) => path.display().to_string(),
    }
}

fn is_pairable(facts: &DocFacts) -> bool {
    match facts.key {
        DocKey::File(_) => true,
        DocKey::Draft { row } => row.is_some() && is_nonblank_draft(facts),
    }
}

fn holds_unsaved_text(facts: &DocFacts) -> bool {
    facts.dirty || matches!(facts.key, DocKey::Draft { .. })
}

fn reopened_from_disk(after: &DocFacts) -> bool {
    after.disk.as_deref() == Some(after.content.as_str())
}

fn mismatch(before: &DocFacts, after: Option<&DocFacts>, disclosed: Disclosed) -> Option<String> {
    let name = describe(&before.key);
    let Some(after) = after else {
        let draft_lost_to_disclosed_degrade =
            disclosed.recovery_degraded && matches!(before.key, DocKey::Draft { .. });
        return (!draft_lost_to_disclosed_degrade)
            .then(|| format!("{name} was open before the restart and is gone after it"));
    };
    if holds_unsaved_text(before) {
        if after.content != before.content {
            let lost_to_disclosed_degrade =
                disclosed.store_unreachable() && reopened_from_disk(after);
            return (!lost_to_disclosed_degrade).then(|| {
                format!(
                    "{name}: unsaved text before the restart {:?} != after {:?}",
                    trunc(&before.content, 80),
                    trunc(&after.content, 80)
                )
            });
        }
    } else if !reopened_from_disk(after) {
        return Some(format!(
            "{name}: had no unsaved changes before the restart, yet reopens as {:?} \
             instead of the file's {:?}",
            trunc(&after.content, 80),
            trunc(after.disk.as_deref().unwrap_or("<unreadable>"), 80)
        ));
    } else if after.content != before.content {
        return None;
    }
    if after.history_excused(disclosed)
        || (after.undo_depth, after.redo_depth) == (before.undo_depth, before.redo_depth)
    {
        return None;
    }
    Some(format!(
        "{name}: undo/redo depth before the restart {}/{} != after {}/{} and no history loss \
         was reported to the user",
        before.undo_depth, before.redo_depth, after.undo_depth, after.redo_depth
    ))
}

fn owed_back(stranded: &DocFacts, reopened: Option<&DocFacts>) -> bool {
    match stranded.key {
        DocKey::Draft { .. } => is_pairable(stranded),
        DocKey::File(_) => {
            stranded.dirty && reopened.is_some_and(|after| after.disk == stranded.disk)
        }
    }
}

fn find<'a>(docs: &'a [DocFacts], key: &DocKey) -> Option<&'a DocFacts> {
    docs.iter().find(|candidate| candidate.key == *key)
}

pub fn restart_undo(
    before: &[DocFacts],
    stranded: &[DocFacts],
    after: &[DocFacts],
    disclosed: Disclosed,
) -> Option<Violation> {
    let as_kept = Disclosed {
        session_degraded: false,
        ..disclosed
    };
    let open = before
        .iter()
        .filter(|facts| is_pairable(facts))
        .find_map(|facts| {
            let reopened = find(after, &facts.key);
            let why = mismatch(facts, reopened, disclosed)?;
            find(stranded, &facts.key)
                .is_none_or(|left| mismatch(left, reopened, as_kept).is_some())
                .then_some(why)
        });
    let kept_in_the_file = || {
        stranded.iter().find_map(|facts| {
            let reopened = find(after, &facts.key);
            owed_back(facts, reopened)
                .then(|| mismatch(facts, reopened, as_kept))
                .flatten()
        })
    };
    open.or_else(kept_in_the_file)
        .map(|why| Violation::new("RESTART-UNDO", why))
}

fn wrong_previous_text(name: &str, previous: &PreviousText) -> Option<String> {
    (previous.one_undo_back != previous.expected).then(|| {
        format!(
            "{name}: the file changed on disk while closed, yet one undo from the reloaded text \
             gave {:?} instead of the text the user left, {:?}",
            trunc(&previous.one_undo_back, 80),
            trunc(&previous.expected, 80)
        )
    })
}

pub fn restart_undo_round_trip(trip: &RoundTrip) -> Option<Violation> {
    let name = describe(&trip.key);
    let why = (!trip.reached_undo_floor)
        .then(|| format!("{name}: undo did not reach the start of the recovered history"))
        .or_else(|| {
            (!trip.reached_redo_start).then(|| {
                format!("{name}: redo did not return to where the recovered document stood")
            })
        })
        .or_else(|| {
            (trip.after != trip.before).then(|| {
                format!(
                    "{name}: undoing all the way and redoing back gave {:?}, not the recovered {:?}",
                    trunc(&trip.after, 80),
                    trunc(&trip.before, 80)
                )
            })
        })
        .or_else(|| {
            trip.previous
                .as_ref()
                .and_then(|previous| wrong_previous_text(&name, previous))
        })?;
    Some(Violation::new("RESTART-UNDO", why))
}

pub fn stranded_follow_rename(stranded: &mut [DocFacts], from: &Path, to: &Path) {
    for facts in stranded.iter_mut() {
        if matches!(&facts.key, DocKey::File(path) if path == from) {
            facts.key = DocKey::File(to.to_path_buf());
        }
    }
}
