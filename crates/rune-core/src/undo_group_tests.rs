#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::buffer::AppliedEdit;
use crate::coords::{BufferOffset, VisualCol};
use crate::cursor::{Cursor, CursorId};
use crate::undo::{EditKind, Journal, Step};

pub(super) fn cursor_at(offset: usize) -> Cursor {
    Cursor {
        position: BufferOffset(offset),
        anchor: BufferOffset(offset),
        desired_col: VisualCol(0),
        id: CursorId::FIRST,
    }
}

pub(super) fn step(kind: EditKind, from: usize, to: usize, edit: (&str, &str)) -> Step {
    Step {
        edits: vec![AppliedEdit {
            start: from.min(to),
            end: from.min(to) + edit.1.len(),
            deleted: edit.0.to_string(),
            insert: edit.1.to_string(),
        }],
        cursors_before: vec![cursor_at(from)],
        cursors_after: vec![cursor_at(to)],
        kind,
        seals_before: false,
    }
}

pub(super) struct Script {
    pub(super) steps: Vec<Step>,
    at: usize,
    seal_next: bool,
}

impl Script {
    pub(super) fn new() -> Script {
        Script {
            steps: Vec::new(),
            at: 0,
            seal_next: false,
        }
    }

    fn record(&mut self, mut step: Step) {
        step.seals_before = std::mem::take(&mut self.seal_next);
        self.steps.push(step);
    }

    pub(super) fn typed(mut self, text: &str) -> Script {
        for ch in text.chars() {
            let s = ch.to_string();
            let to = self.at + s.len();
            self.record(step(EditKind::Insert, self.at, to, ("", &s)));
            self.at = to;
        }
        self
    }

    pub(super) fn inserted(mut self, text: &str) -> Script {
        let to = self.at + text.len();
        self.record(step(EditKind::Insert, self.at, to, ("", text)));
        self.at = to;
        self
    }

    pub(super) fn pasted(mut self, text: &str) -> Script {
        let to = self.at + text.len();
        self.record(step(EditKind::Paste, self.at, to, ("", text)));
        self.at = to;
        self
    }

    pub(super) fn backspaced(self, removed: &str) -> Script {
        self.removed_left(EditKind::DeleteLeft, removed)
    }

    pub(super) fn word_deleted_left(self, removed: &str) -> Script {
        self.removed_left(EditKind::DeleteWordLeft, removed)
    }

    fn removed_left(mut self, kind: EditKind, removed: &str) -> Script {
        let to = self.at - removed.len();
        self.record(step(kind, self.at, to, (removed, "")));
        self.at = to;
        self
    }

    pub(super) fn deleted_right(mut self, removed: &str) -> Script {
        self.record(step(EditKind::DeleteRight, self.at, self.at, (removed, "")));
        self
    }

    pub(super) fn other(mut self) -> Script {
        self.record(step(EditKind::Other, self.at, self.at, ("x", "y")));
        self
    }

    pub(super) fn cursor_moved_to(mut self, offset: usize) -> Script {
        self.at = offset;
        self
    }

    pub(super) fn sealed(mut self) -> Script {
        self.seal_next = true;
        self
    }

    pub(super) fn journal(&self) -> Journal {
        let mut journal = Journal::new();
        for s in &self.steps {
            journal.push(s.clone());
        }
        journal
    }

    pub(super) fn groups(&self) -> Vec<usize> {
        undo_group_sizes(&mut self.journal())
    }
}

pub(super) fn undo_group_sizes(journal: &mut Journal) -> Vec<usize> {
    let mut sizes = Vec::new();
    while journal.undo_group_len() > 0 {
        let len = journal.undo_group_len();
        sizes.push(len);
        for _ in 0..len {
            let (_, token) = journal.undo_peek().expect("a step to undo");
            journal.commit(token);
        }
    }
    sizes.reverse();
    sizes
}

#[test]
fn a_word_typed_in_one_run_is_one_group() {
    assert_eq!(Script::new().typed("hello").groups(), [5]);
}

#[test]
fn a_word_after_one_space_joins_the_space() {
    assert_eq!(Script::new().typed("foo bar").groups(), [3, 4]);
}

#[test]
fn a_word_after_two_spaces_starts_a_group() {
    assert_eq!(Script::new().typed("foo  bar").groups(), [3, 2, 3]);
}

#[test]
fn a_third_space_joins_the_space_run() {
    assert_eq!(Script::new().typed("a   b").groups(), [1, 3, 1]);
}

#[test]
fn enter_starts_a_group() {
    assert_eq!(Script::new().typed("abc\ndef").groups(), [3, 4]);
}

#[test]
fn enter_after_a_space_starts_a_group() {
    assert_eq!(Script::new().typed("ab \ncd").groups(), [2, 1, 3]);
}

#[test]
fn a_multi_char_insert_starts_a_group_and_typing_joins_it() {
    assert_eq!(
        Script::new().typed("ab").inserted("()").typed("c").groups(),
        [2, 2]
    );
}

#[test]
fn an_insert_that_replaces_text_starts_a_group() {
    let mut script = Script::new().typed("ab");
    script.steps.push(Step {
        edits: vec![AppliedEdit {
            start: 1,
            end: 2,
            deleted: "b".to_string(),
            insert: "c".to_string(),
        }],
        cursors_before: vec![cursor_at(2)],
        cursors_after: vec![cursor_at(2)],
        kind: EditKind::Insert,
        seals_before: false,
    });
    assert_eq!(script.groups(), [2, 1]);
}

#[test]
fn backspace_run_is_one_group() {
    assert_eq!(
        Script::new()
            .typed("abc")
            .backspaced("c")
            .backspaced("b")
            .backspaced("a")
            .groups(),
        [3, 3]
    );
}

#[test]
fn delete_right_run_is_one_group() {
    assert_eq!(
        Script::new()
            .typed("abc")
            .cursor_moved_to(0)
            .deleted_right("a")
            .deleted_right("b")
            .groups(),
        [3, 2]
    );
}

#[test]
fn switching_from_backspace_to_delete_starts_a_group() {
    assert_eq!(
        Script::new()
            .typed("abcd")
            .backspaced("d")
            .backspaced("c")
            .deleted_right("x")
            .deleted_right("y")
            .groups(),
        [4, 2, 2]
    );
}

#[test]
fn typing_after_a_backspace_run_starts_a_group() {
    assert_eq!(
        Script::new()
            .typed("ab")
            .backspaced("b")
            .typed("cd")
            .groups(),
        [2, 1, 2]
    );
}

#[test]
fn a_backspace_over_a_newline_is_isolated() {
    assert_eq!(
        Script::new()
            .typed("a\n")
            .backspaced("\n")
            .backspaced("a")
            .groups(),
        [1, 1, 1, 1]
    );
}

#[test]
fn a_backspace_over_a_crlf_breaks_the_backspace_run_on_both_sides() {
    assert_eq!(
        Script::new()
            .typed("a")
            .inserted("\r\n")
            .typed("b")
            .backspaced("b")
            .backspaced("\r\n")
            .backspaced("a")
            .groups(),
        [1, 2, 1, 1, 1]
    );
}

#[test]
fn a_backspace_removing_several_chars_is_isolated() {
    assert_eq!(
        Script::new()
            .typed("foo bar")
            .backspaced("bar")
            .backspaced(" ")
            .backspaced("o")
            .groups(),
        [3, 4, 1, 2]
    );
}

#[test]
fn a_one_letter_word_delete_is_isolated_from_the_backspace_run() {
    assert_eq!(
        Script::new()
            .typed("abc")
            .backspaced("c")
            .word_deleted_left("b")
            .backspaced("a")
            .groups(),
        [3, 1, 1, 1]
    );
}

#[test]
fn a_raw_byte_codepoint_counts_as_one_char() {
    let raw = "\u{10FF80}";
    assert_eq!(
        Script::new()
            .typed("a\u{10FF80}\u{10FF80}")
            .backspaced(raw)
            .backspaced(raw)
            .groups(),
        [3, 2]
    );
}

#[test]
fn cursor_jump_starts_a_group() {
    assert_eq!(
        Script::new()
            .typed("ab")
            .cursor_moved_to(10)
            .typed("c")
            .groups(),
        [2, 1]
    );
}

#[test]
fn paste_is_isolated() {
    assert_eq!(
        Script::new().typed("a").pasted("xyz").typed("bc").groups(),
        [1, 1, 2]
    );
}

#[test]
fn cut_and_strip_and_other_are_each_isolated() {
    let mut script = Script::new().typed("ab");
    script.steps.push(step(EditKind::Cut, 2, 0, ("ab", "")));
    script.at = 0;
    script
        .steps
        .push(step(EditKind::StripTrailingWhitespace, 0, 0, ("  ", "")));
    let script = script.other().other();
    assert_eq!(script.groups(), [2, 1, 1, 1, 1]);
}

#[test]
fn a_lineage_of_only_other_steps_is_one_group_per_step() {
    assert_eq!(Script::new().other().other().other().groups(), [1, 1, 1]);
}

#[test]
fn a_journal_whose_first_step_is_a_space_starts_a_group_the_word_joins() {
    assert_eq!(Script::new().typed(" ab").groups(), [3]);
}

#[test]
fn multi_cursor_typing_groups_like_single_cursor() {
    let mut steps = Vec::new();
    let mut at = (0usize, 10usize);
    for ch in "foo bar".chars() {
        let s = ch.to_string();
        let edit = |start: usize| AppliedEdit {
            start,
            end: start + s.len(),
            deleted: String::new(),
            insert: s.clone(),
        };
        steps.push(Step {
            edits: vec![edit(at.0), edit(at.1)],
            cursors_before: vec![cursor_at(at.0), cursor_at(at.1)],
            cursors_after: vec![cursor_at(at.0 + s.len()), cursor_at(at.1 + s.len())],
            kind: EditKind::Insert,
            seals_before: false,
        });
        at = (at.0 + s.len(), at.1 + s.len());
    }
    assert_eq!(Journal::from_parts(steps, Vec::new()).undo_group_len(), 4);
}

#[test]
fn cursors_inserting_different_chars_start_a_group() {
    let mut script = Script::new().typed("ab");
    let mut mixed = step(EditKind::Insert, 2, 3, ("", "c"));
    mixed.edits.push(AppliedEdit {
        start: 5,
        end: 6,
        deleted: String::new(),
        insert: "d".to_string(),
    });
    script.steps.push(mixed);
    assert_eq!(script.groups(), [2, 1]);
}

#[test]
fn an_insert_without_edits_starts_a_group() {
    let mut script = Script::new().typed("ab");
    script.steps.push(Step {
        edits: Vec::new(),
        cursors_before: vec![cursor_at(2)],
        cursors_after: vec![cursor_at(2)],
        kind: EditKind::Insert,
        seals_before: false,
    });
    assert_eq!(script.groups(), [2, 1]);
}
