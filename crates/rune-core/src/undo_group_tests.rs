#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::buffer::AppliedEdit;
use crate::coords::{BufferOffset, VisualCol};
use crate::cursor::{Cursor, CursorId};
use crate::undo::{EditKind, Journal, Step};

fn cursor_at(offset: usize) -> Cursor {
    Cursor {
        position: BufferOffset(offset),
        anchor: BufferOffset(offset),
        desired_col: VisualCol(0),
        id: CursorId::FIRST,
    }
}

fn step(kind: EditKind, from: usize, to: usize, edit: (&str, &str)) -> Step {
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
    }
}

struct Script {
    steps: Vec<Step>,
    at: usize,
}

impl Script {
    fn new() -> Script {
        Script {
            steps: Vec::new(),
            at: 0,
        }
    }

    fn typed(mut self, text: &str) -> Script {
        for ch in text.chars() {
            let s = ch.to_string();
            let to = self.at + s.len();
            self.steps
                .push(step(EditKind::Insert, self.at, to, ("", &s)));
            self.at = to;
        }
        self
    }

    fn inserted(mut self, text: &str) -> Script {
        let to = self.at + text.len();
        self.steps
            .push(step(EditKind::Insert, self.at, to, ("", text)));
        self.at = to;
        self
    }

    fn pasted(mut self, text: &str) -> Script {
        let to = self.at + text.len();
        self.steps
            .push(step(EditKind::Paste, self.at, to, ("", text)));
        self.at = to;
        self
    }

    fn backspaced(mut self, removed: &str) -> Script {
        let to = self.at - removed.len();
        self.steps
            .push(step(EditKind::DeleteLeft, self.at, to, (removed, "")));
        self.at = to;
        self
    }

    fn deleted_right(mut self, removed: &str) -> Script {
        self.steps
            .push(step(EditKind::DeleteRight, self.at, self.at, (removed, "")));
        self
    }

    fn other(mut self) -> Script {
        self.steps
            .push(step(EditKind::Other, self.at, self.at, ("x", "y")));
        self
    }

    fn cursor_moved_to(mut self, offset: usize) -> Script {
        self.at = offset;
        self
    }

    fn journal(&self) -> Journal {
        let mut journal = Journal::new();
        for s in &self.steps {
            journal.push(s.clone());
        }
        journal
    }

    fn groups(&self) -> Vec<usize> {
        undo_group_sizes(&mut self.journal())
    }
}

fn undo_all(journal: &mut Journal, sizes: &mut Vec<usize>) {
    while journal.undo_group_len() > 0 {
        let len = journal.undo_group_len();
        sizes.push(len);
        for _ in 0..len {
            let (_, token) = journal.undo_peek().expect("a step to undo");
            journal.commit(token);
        }
    }
}

fn undo_group_sizes(journal: &mut Journal) -> Vec<usize> {
    let mut sizes = Vec::new();
    undo_all(journal, &mut sizes);
    sizes.reverse();
    sizes
}

fn redo_group_sizes(journal: &mut Journal) -> Vec<usize> {
    let mut sizes = Vec::new();
    while journal.redo_group_len() > 0 {
        let len = journal.redo_group_len();
        sizes.push(len);
        for _ in 0..len {
            let (_, token) = journal.redo_peek().expect("a step to redo");
            journal.commit(token);
        }
    }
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
fn typing_over_a_selection_starts_a_group() {
    let mut script = Script::new().typed("ab");
    script.steps.push(Step {
        edits: vec![AppliedEdit {
            start: 0,
            end: 1,
            deleted: "ab".to_string(),
            insert: "c".to_string(),
        }],
        cursors_before: vec![cursor_at(2)],
        cursors_after: vec![cursor_at(1)],
        kind: EditKind::Insert,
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
fn a_backspace_over_a_crlf_is_isolated() {
    assert_eq!(
        Script::new()
            .typed("a")
            .inserted("\r\n")
            .backspaced("\r\n")
            .backspaced("a")
            .groups(),
        [1, 1, 1, 1]
    );
}

#[test]
fn a_word_delete_is_isolated() {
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
    });
    assert_eq!(script.groups(), [2, 1]);
}

#[test]
fn an_empty_journal_has_no_groups() {
    let journal = Journal::new();
    assert_eq!((journal.undo_group_len(), journal.redo_group_len()), (0, 0));
    let rebuilt = Journal::from_parts(Vec::new(), Vec::new());
    assert_eq!((rebuilt.undo_group_len(), rebuilt.redo_group_len()), (0, 0));
}

#[test]
fn a_single_step_is_a_group_of_one_in_either_direction() {
    let mut journal = Script::new().typed("a").journal();
    assert_eq!((journal.undo_group_len(), journal.redo_group_len()), (1, 0));
    let (_, token) = journal.undo_peek().expect("a step to undo");
    journal.commit(token);
    assert_eq!((journal.undo_group_len(), journal.redo_group_len()), (0, 1));
}

#[test]
fn redo_groups_mirror_undo_groups() {
    let mut journal = Script::new()
        .typed("foo  bar\nbaz")
        .backspaced("z")
        .backspaced("a")
        .pasted("q")
        .journal();
    let undone = undo_group_sizes(&mut journal);
    assert_eq!(redo_group_sizes(&mut journal), undone);
}

#[test]
fn from_parts_groups_like_live_pushes() {
    let script = Script::new()
        .typed("foo  bar\nbaz")
        .backspaced("z")
        .pasted("q")
        .cursor_moved_to(0)
        .typed("x");
    for split in 0..=script.steps.len() {
        let mut live = script.journal();
        while live.pos() > split {
            let (_, token) = live.undo_peek().expect("a step to undo");
            live.commit(token);
        }
        let (done, undone) = script.steps.split_at(split);
        let replayed = Journal::from_parts(done.to_vec(), undone.to_vec());
        assert_eq!(replayed, live, "split at {split}");
    }
}

#[test]
fn truncating_redo_tail_keeps_groups_consistent() {
    let script = Script::new().typed("ab").pasted("xyz");
    let mut journal = script.journal();
    let (_, token) = journal.undo_peek().expect("a step to undo");
    journal.commit(token);
    journal.push(step(EditKind::Insert, 2, 3, ("", "c")));
    assert_eq!(undo_group_sizes(&mut journal), [3]);
}

#[test]
fn truncating_redo_tail_rebuilds_the_same_journal_as_fresh_pushes() {
    let mut journal = Script::new().typed("foo  bar").journal();
    while journal.pos() > 4 {
        let (_, token) = journal.undo_peek().expect("a step to undo");
        journal.commit(token);
    }
    let next = step(EditKind::Insert, 4, 5, ("", "x"));
    journal.push(next.clone());

    let mut fresh_steps = Script::new().typed("foo ").steps;
    fresh_steps.push(next);
    assert_eq!(journal, Journal::from_parts(fresh_steps, Vec::new()));
    assert_eq!(undo_group_sizes(&mut journal), [3, 2]);
}
