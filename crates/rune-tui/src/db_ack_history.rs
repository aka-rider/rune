use super::BindMode;
use crate::app::App;
use crate::document::{DocumentId, Hydration};
use crate::messages;
use rune_core::undo::Journal;
use rune_db::{HistoryLoss, Lineage, LoadResult, ScratchRecovery, StoredWrap};

#[derive(Clone, Copy)]
pub(super) enum Declined {
    EditedWhileLoading,
    FileChangedWhileLoading,
}

impl Declined {
    fn text(self) -> &'static str {
        match self {
            Declined::EditedWhileLoading => {
                "earlier undo history unavailable \u{2014} edited while loading"
            }
            Declined::FileChangedWhileLoading => {
                "earlier undo history unavailable \u{2014} the file changed while loading"
            }
        }
    }
}

pub(super) struct Restored {
    pub(super) hydration: Option<Hydration>,
    pub(super) mode: BindMode,
    pub(super) declined: Option<Declined>,
}

fn seeding_verdict(
    app: &App,
    id: DocumentId,
    load_result: &LoadResult,
    unchanged_since_issue: bool,
) -> Result<(), Declined> {
    let doc = app.doc(id).ok_or(Declined::EditedWhileLoading)?;
    if !unchanged_since_issue || !doc.accepts_history() {
        return Err(Declined::EditedWhileLoading);
    }
    if doc.buffer().content() != load_result.disk_content {
        return Err(Declined::FileChangedWhileLoading);
    }
    Ok(())
}

pub(super) fn restore(
    app: &mut App,
    id: DocumentId,
    load_result: &LoadResult,
    issued_version: Option<u64>,
) -> Option<Restored> {
    let unchanged_since_issue = issued_version == Some(app.doc(id)?.buffer().version());
    let verdict = seeding_verdict(app, id, load_result, unchanged_since_issue);
    let doc = app.doc_mut(id)?;
    let history = &load_result.history;
    if verdict.is_ok() {
        let hydration = doc.restore_lineage(
            &load_result.disk_content,
            &load_result.recovered.content,
            &load_result.recovered.cursors,
            journal_of(history),
        );
        return Some(Restored {
            hydration: Some(hydration),
            mode: BindMode::Seeded {
                pos: history.done.len(),
            },
            declined: None,
        });
    }
    let hydration = unchanged_since_issue.then(|| {
        doc.hydrate(
            &load_result.disk_content,
            &load_result.recovered.content,
            &load_result.recovered.cursors,
        )
    });
    Some(Restored {
        hydration,
        mode: BindMode::Restarted,
        declined: verdict.err(),
    })
}

fn report_losses(app: &mut App, id: DocumentId, losses: &[HistoryLoss]) {
    for loss in losses {
        match loss {
            HistoryLoss::Unreplayable(fault) => messages::history_loss(
                app,
                messages::Severity::Warn,
                id,
                format!(
                    "earlier undo history could not be replayed ({fault}) \u{2014} undo starts here"
                ),
            ),
            HistoryLoss::Unreadable => messages::history_loss(
                app,
                messages::Severity::Warn,
                id,
                "earlier undo history could not be read \u{2014} undo starts here",
            ),
            HistoryLoss::BaselineMissing => messages::history_loss(
                app,
                messages::Severity::Warn,
                id,
                "the saved copy that earlier undo history grew from is missing \u{2014} undo starts here",
            ),
            HistoryLoss::PositionRepaired => messages::history_loss(
                app,
                messages::Severity::Warn,
                id,
                "the stored undo position was out of range \u{2014} showing the latest text",
            ),
            HistoryLoss::Truncated => messages::history_loss(
                app,
                messages::Severity::Warn,
                id,
                "the undo history was too long \u{2014} only the latest steps around your position were kept",
            ),
            HistoryLoss::RedoTailDropped => messages::info(
                app,
                "the file changed on disk \u{2014} earlier redo steps no longer apply",
            ),
            HistoryLoss::MergeNotResumed => messages::history_loss(
                app,
                messages::Severity::Warn,
                id,
                "the interrupted merge could not be resumed \u{2014} your text is recovered",
            ),
        }
    }
}

fn report_wrap(app: &mut App, id: DocumentId, stored: StoredWrap) {
    if stored == StoredWrap::Unreadable {
        messages::history_loss(
            app,
            messages::Severity::Warn,
            id,
            "the saved word wrap choice could not be read \u{2014} using the default",
        );
    }
}

pub(super) fn report_history(
    app: &mut App,
    id: DocumentId,
    load_result: &LoadResult,
    declined: Option<Declined>,
) {
    report_losses(app, id, &load_result.history_losses);
    report_wrap(app, id, load_result.word_wrap);
    let history = &load_result.history;
    let discarded = !history.done.is_empty() || !history.undone.is_empty();
    if let Some(reason) = declined
        && discarded
    {
        messages::history_loss(app, messages::Severity::Info, id, reason.text());
    }
}

fn journal_of(history: &Lineage) -> Journal {
    Journal::from_parts(
        history.done.iter().map(|s| s.step.clone()).collect(),
        history.undone.iter().map(|s| s.step.clone()).collect(),
    )
}

fn restore_scratch(app: &mut App, id: DocumentId, recovery: &ScratchRecovery) -> bool {
    let Some(doc) = app.doc_mut(id) else {
        return false;
    };
    let recovered = &recovery.recovered;
    let blank = doc.buffer().content().to_string();
    match &recovery.history {
        Some(history) => {
            doc.restore_lineage(
                &blank,
                &recovered.content,
                &recovered.cursors,
                journal_of(history),
            );
        }
        None => {
            doc.hydrate(&blank, &recovered.content, &recovered.cursors);
        }
    }
    report_losses(app, id, &recovery.history_losses);
    report_wrap(app, id, recovery.word_wrap);
    true
}

pub(super) fn adopt_scratch(
    app: &mut App,
    id: DocumentId,
    row_id: i64,
    recovery: &ScratchRecovery,
) {
    let Some(claim) = super::claim_row(app, id, row_id) else {
        return;
    };
    if !restore_scratch(app, id, recovery) {
        return;
    }
    match &recovery.history {
        Some(history) => {
            let mode = BindMode::Seeded {
                pos: history.done.len(),
            };
            super::scratch::bind_scratch_row(
                app,
                id,
                claim,
                history,
                &recovery.recovered.content,
                mode,
                recovery.word_wrap,
            );
        }
        None => super::scratch::bind_scratch_row(
            app,
            id,
            claim,
            &Lineage::default(),
            "",
            BindMode::Restarted,
            recovery.word_wrap,
        ),
    }
}

pub(super) fn adopt_unbound_scratch(app: &mut App, id: DocumentId, recovery: &ScratchRecovery) {
    restore_scratch(app, id, recovery);
}
