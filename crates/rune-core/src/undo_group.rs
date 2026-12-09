use crate::undo::{EditKind, Step};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OpType {
    #[default]
    Other,
    DeletingLeft,
    DeletingRight,
    TypingOther,
    TypingFirstSpace,
    TypingConsecutiveSpace,
}

#[derive(PartialEq, Eq)]
enum OpClass {
    Space,
    Op(OpType),
}

impl OpType {
    fn is_typing(self) -> bool {
        matches!(
            self,
            OpType::TypingOther | OpType::TypingFirstSpace | OpType::TypingConsecutiveSpace
        )
    }

    fn typing_space_after(prev: OpType) -> OpType {
        if prev.class() == OpClass::Space {
            OpType::TypingConsecutiveSpace
        } else {
            OpType::TypingFirstSpace
        }
    }

    fn should_push_between(prev: OpType, next: OpType) -> bool {
        if prev.is_typing() && !next.is_typing() {
            return true;
        }
        if prev == OpType::TypingFirstSpace {
            return false;
        }
        prev.class() != next.class()
    }

    fn class(self) -> OpClass {
        match self {
            OpType::TypingFirstSpace | OpType::TypingConsecutiveSpace => OpClass::Space,
            op => OpClass::Op(op),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark {
    op: OpType,
    starts_group: bool,
    ends_group_after: bool,
}

impl Mark {
    fn joining(op: OpType) -> Mark {
        Mark {
            op,
            starts_group: false,
            ends_group_after: false,
        }
    }

    fn starting(op: OpType) -> Mark {
        Mark {
            op,
            starts_group: true,
            ends_group_after: false,
        }
    }

    fn isolated() -> Mark {
        Mark {
            op: OpType::Other,
            starts_group: true,
            ends_group_after: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    step: Step,
    mark: Mark,
}

impl Entry {
    pub(crate) fn after(prev: Option<&Entry>, step: Step) -> Entry {
        let mark = match prev {
            None => Mark {
                starts_group: true,
                ..classify(OpType::Other, &step)
            },
            Some(prev) => {
                let content = classify(prev.mark.op, &step);
                let forced = step.seals_before
                    || prev.mark.ends_group_after
                    || step.cursors_before != prev.step.cursors_after;
                Mark {
                    starts_group: content.starts_group || forced,
                    ..content
                }
            }
        };
        Entry { step, mark }
    }

    pub(crate) fn step(&self) -> &Step {
        &self.step
    }

    pub(crate) fn starts_group(&self) -> bool {
        self.mark.starts_group
    }
}

fn classify(prev_op: OpType, step: &Step) -> Mark {
    match step.kind {
        EditKind::Insert => match single_inserted_char(step) {
            Some('\n') | None => Mark::starting(OpType::TypingOther),
            Some(' ') => typing(prev_op, OpType::typing_space_after(prev_op)),
            Some(_) => typing(prev_op, OpType::TypingOther),
        },
        EditKind::DeleteLeft if removes_one_char_per_edit(step) => {
            deleting(prev_op, OpType::DeletingLeft)
        }
        EditKind::DeleteRight if removes_one_char_per_edit(step) => {
            deleting(prev_op, OpType::DeletingRight)
        }
        EditKind::DeleteLeft
        | EditKind::DeleteRight
        | EditKind::DeleteWordLeft
        | EditKind::DeleteWordRight
        | EditKind::Paste
        | EditKind::Cut
        | EditKind::StripTrailingWhitespace
        | EditKind::Other => Mark::isolated(),
    }
}

fn typing(prev_op: OpType, op: OpType) -> Mark {
    Mark {
        op,
        starts_group: OpType::should_push_between(prev_op, op),
        ends_group_after: false,
    }
}

fn deleting(prev_op: OpType, op: OpType) -> Mark {
    if prev_op == op {
        Mark::joining(op)
    } else {
        Mark::starting(op)
    }
}

fn single_inserted_char(step: &Step) -> Option<char> {
    let mut found = None;
    for edit in &step.edits {
        if !edit.deleted.is_empty() {
            return None;
        }
        let ch = one_char(&edit.insert)?;
        if *found.get_or_insert(ch) != ch {
            return None;
        }
    }
    found
}

fn removes_one_char_per_edit(step: &Step) -> bool {
    !step.edits.is_empty()
        && step
            .edits
            .iter()
            .all(|e| e.insert.is_empty() && one_char(&e.deleted).is_some_and(|c| c != '\n'))
}

fn one_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

#[cfg(test)]
#[path = "undo_group_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "undo_group_journal_tests.rs"]
mod journal_tests;
