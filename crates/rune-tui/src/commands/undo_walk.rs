use rune_core::buffer::{AppliedEdit, Buffer, BufferError};
use rune_core::cursor::{Cursor, CursorSet};
use rune_core::undo::{self, Journal, JournalCommit, Step, UNDO_WINDOW};

use crate::app::App;
use crate::db_enqueue as db;
use crate::document::{DocumentId, ReadOnly};
use crate::merge::ranges::{self, Delta};
use crate::messages;

pub fn undo(app: &mut App, id: DocumentId) {
    walk(app, id, &UNDO);
}

pub fn redo(app: &mut App, id: DocumentId) {
    walk(app, id, &REDO);
}

struct Way {
    verb: &'static str,
    exhausted: fn(&Journal) -> String,
    group_len: fn(&Journal) -> usize,
    steps: fn(&Journal, usize) -> Vec<(&Step, JournalCommit)>,
    apply: fn(&mut Buffer, &[AppliedEdit]) -> Result<(), BufferError>,
    landing_cursors: fn(&Step) -> &[Cursor],
    deltas: fn(&[AppliedEdit]) -> Vec<Delta>,
    nav_shifts: fn(&[AppliedEdit]) -> Vec<NavShift>,
}

const UNDO: Way = Way {
    verb: "undo",
    exhausted: |journal| match journal.floor() {
        0 => "nothing to undo".to_string(),
        _ => format!("nothing more to undo \u{2014} only the latest {UNDO_WINDOW} steps are kept"),
    },
    group_len: Journal::undo_group_len,
    steps: |journal, count| journal.undo_steps(count).collect(),
    apply: undo::apply_inverse_in_place,
    landing_cursors: |step| &step.cursors_before,
    deltas: ranges::inverse_deltas,
    nav_shifts: |edits| {
        edits
            .iter()
            .map(|ae| NavShift {
                start: ae.start,
                removed: ae.insert.len(),
                inserted: ae.deleted.len(),
            })
            .collect()
    },
};

const REDO: Way = Way {
    verb: "redo",
    exhausted: |_| "nothing to redo".to_string(),
    group_len: Journal::redo_group_len,
    steps: |journal, count| journal.redo_steps(count).collect(),
    apply: undo::reapply_in_place,
    landing_cursors: |step| &step.cursors_after,
    deltas: ranges::forward_deltas,
    nav_shifts: |edits| {
        edits
            .iter()
            .rev()
            .map(|ae| NavShift {
                start: ae.start,
                removed: ae.deleted.len(),
                inserted: ae.insert.len(),
            })
            .collect()
    },
};

struct NavShift {
    start: usize,
    removed: usize,
    inserted: usize,
}

struct Walked<'s, 'j> {
    buffer: Buffer,
    landed: &'s [(&'j Step, JournalCommit)],
    failure: Option<BufferError>,
}

fn walk(app: &mut App, id: DocumentId, way: &Way) {
    let Some(doc) = app.doc(id) else { return };
    if doc.read_only == ReadOnly::Reading {
        app.refuse_if_read_only(ReadOnly::Reading);
        return;
    }
    let merging = merge_active_on(app, id);
    let count = if merging {
        1
    } else {
        (way.group_len)(&doc.journal)
    };
    let steps = (way.steps)(&doc.journal, count);
    if steps.is_empty() {
        let text = (way.exhausted)(&doc.journal);
        messages::warn(app, text);
        return;
    }
    let Walked {
        buffer,
        landed,
        failure,
    } = apply_steps(doc.buffer(), &steps, way);

    if let Some(&(last, commit)) = landed.last() {
        let edits: Vec<&[AppliedEdit]> = landed.iter().map(|(s, _)| s.edits.as_slice()).collect();
        let nav_shifts: Vec<NavShift> = edits.iter().flat_map(|e| (way.nav_shifts)(e)).collect();
        let deltas: Option<Vec<Delta>> =
            merging.then(|| edits.iter().flat_map(|e| (way.deltas)(e)).collect());
        let cursors = CursorSet::new_from((way.landing_cursors)(last));
        land(app, id, buffer, cursors, commit, &nav_shifts);
        match deltas {
            Some(deltas) => ranges::rederive_after_jump(app, id, &deltas),
            None => db::probe(app, id),
        }
        db::move_undo_pos(app, id, commit.target());
    }
    if let Some(e) = failure {
        messages::error(app, format!("{} failed: {e}", way.verb));
    }
}

fn apply_steps<'s, 'j>(
    start: &Buffer,
    steps: &'s [(&'j Step, JournalCommit)],
    way: &Way,
) -> Walked<'s, 'j> {
    let mut buffer = start.clone();
    for (index, (step, _)) in steps.iter().enumerate() {
        if let Err(e) = (way.apply)(&mut buffer, &step.edits) {
            let (landed, _) = steps.split_at(index);
            return Walked {
                buffer,
                landed,
                failure: Some(e),
            };
        }
    }
    Walked {
        buffer,
        landed: steps,
        failure: None,
    }
}

fn land(
    app: &mut App,
    id: DocumentId,
    buffer: Buffer,
    cursors: CursorSet,
    commit: JournalCommit,
    nav_shifts: &[NavShift],
) {
    let Some(doc) = app.doc_mut(id) else { return };
    doc.install(buffer, cursors);
    doc.journal.commit(commit);
    for shift in nav_shifts {
        app.nav_history
            .shift(id, shift.start, shift.removed, shift.inserted);
    }
}

fn merge_active_on(app: &App, id: DocumentId) -> bool {
    matches!(&app.merge, crate::merge::MergeState::Active { doc, .. } if *doc == id)
}
