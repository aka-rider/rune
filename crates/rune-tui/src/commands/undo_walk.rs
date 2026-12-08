use rune_core::buffer::{AppliedEdit, Buffer, BufferError};
use rune_core::cursor::{Cursor, CursorSet};
use rune_core::undo::{Journal, JournalCommit, Step};

use crate::app::App;
use crate::db_enqueue as db;
use crate::document::{DocumentId, ReadOnly};
use crate::merge::ranges::{self, Delta};
use crate::messages;

pub fn undo(app: &mut App, id: DocumentId) {
    walk(app, id, Direction::Undo);
}

pub fn redo(app: &mut App, id: DocumentId) {
    walk(app, id, Direction::Redo);
}

#[derive(Clone, Copy)]
enum Direction {
    Undo,
    Redo,
}

struct NavShift {
    start: usize,
    removed: usize,
    inserted: usize,
}

impl Direction {
    fn verb(self) -> &'static str {
        match self {
            Direction::Undo => "undo",
            Direction::Redo => "redo",
        }
    }

    fn group_len(self, journal: &Journal) -> usize {
        match self {
            Direction::Undo => journal.undo_group_len(),
            Direction::Redo => journal.redo_group_len(),
        }
    }

    fn steps(self, journal: &Journal, count: usize) -> Vec<(&Step, JournalCommit)> {
        match self {
            Direction::Undo => journal.undo_steps(count).collect(),
            Direction::Redo => journal.redo_steps(count).collect(),
        }
    }

    fn apply(self, buffer: &Buffer, edits: &[AppliedEdit]) -> Result<Buffer, BufferError> {
        match self {
            Direction::Undo => rune_core::undo::apply_inverse(buffer, edits),
            Direction::Redo => rune_core::undo::reapply(buffer, edits),
        }
    }

    fn deltas(self, edits: &[AppliedEdit]) -> Vec<Delta> {
        match self {
            Direction::Undo => ranges::inverse_deltas(edits),
            Direction::Redo => ranges::forward_deltas(edits),
        }
    }

    fn landing_cursors(self, step: &Step) -> &[Cursor] {
        match self {
            Direction::Undo => &step.cursors_before,
            Direction::Redo => &step.cursors_after,
        }
    }

    fn nav_shifts(self, edits: &[AppliedEdit]) -> Vec<NavShift> {
        match self {
            Direction::Undo => edits
                .iter()
                .map(|ae| NavShift {
                    start: ae.start,
                    removed: ae.insert.len(),
                    inserted: ae.deleted.len(),
                })
                .collect(),
            Direction::Redo => edits
                .iter()
                .rev()
                .map(|ae| NavShift {
                    start: ae.start,
                    removed: ae.deleted.len(),
                    inserted: ae.insert.len(),
                })
                .collect(),
        }
    }
}

struct Landing {
    buffer: Buffer,
    commit: JournalCommit,
    cursors: Vec<Cursor>,
}

struct Walked {
    landing: Option<Landing>,
    deltas: Vec<Delta>,
    nav_shifts: Vec<NavShift>,
    failure: Option<BufferError>,
}

fn walk(app: &mut App, id: DocumentId, direction: Direction) {
    let Some(doc) = app.doc(id) else { return };
    if doc.read_only == ReadOnly::Reading {
        app.refuse_if_read_only(ReadOnly::Reading);
        return;
    }
    let count = if merge_active_on(app, id) {
        1
    } else {
        direction.group_len(&doc.journal)
    };
    let steps = direction.steps(&doc.journal, count);
    if steps.is_empty() {
        messages::warn(app, format!("nothing to {}", direction.verb()));
        return;
    }
    let pre_content = doc.buffer().content().to_string();
    let walked = apply_all(doc.buffer(), &steps, direction);

    if let Some(landing) = walked.landing {
        let target = landing.commit.target();
        land(app, id, landing, &walked.nav_shifts, &walked.deltas);
        db::move_undo_pos(app, id, target, &pre_content);
    }
    if let Some(e) = walked.failure {
        messages::error(app, format!("{} failed: {e}", direction.verb()));
    }
}

fn apply_all(start: &Buffer, steps: &[(&Step, JournalCommit)], direction: Direction) -> Walked {
    let mut walked = Walked {
        landing: None,
        deltas: Vec::new(),
        nav_shifts: Vec::new(),
        failure: None,
    };
    for &(step, commit) in steps {
        let from = walked.landing.as_ref().map_or(start, |l| &l.buffer);
        match direction.apply(from, &step.edits) {
            Ok(buffer) => {
                walked.deltas.extend(direction.deltas(&step.edits));
                walked.nav_shifts.extend(direction.nav_shifts(&step.edits));
                walked.landing = Some(Landing {
                    buffer,
                    commit,
                    cursors: direction.landing_cursors(step).to_vec(),
                });
            }
            Err(e) => {
                walked.failure = Some(e);
                break;
            }
        }
    }
    walked
}

fn land(
    app: &mut App,
    id: DocumentId,
    landing: Landing,
    nav_shifts: &[NavShift],
    deltas: &[Delta],
) {
    let Some(doc) = app.doc_mut(id) else { return };
    doc.install(landing.buffer, CursorSet::new_from(&landing.cursors));
    doc.journal.commit(landing.commit);
    for shift in nav_shifts {
        app.nav_history
            .shift(id, shift.start, shift.removed, shift.inserted);
    }
    if merge_active_on(app, id) {
        ranges::rederive_after_jump(app, id, deltas);
    } else {
        db::probe(app, id);
    }
}

fn merge_active_on(app: &App, id: DocumentId) -> bool {
    matches!(&app.merge, crate::merge::MergeState::Active { doc, .. } if *doc == id)
}
