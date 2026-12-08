use crate::undo::{EditKind, Step};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OpType {
    #[default]
    Other,
    DeletingLeft,
    DeletingRight,
    TypingOther,
    TypingFirstSpace,
    TypingConsecutiveSpace,
}

impl OpType {
    fn is_typing(self) -> bool {
        matches!(
            self,
            OpType::TypingOther | OpType::TypingFirstSpace | OpType::TypingConsecutiveSpace
        )
    }

    fn is_space(self) -> bool {
        matches!(
            self,
            OpType::TypingFirstSpace | OpType::TypingConsecutiveSpace
        )
    }

    fn typing_space_after(prev: OpType) -> OpType {
        if prev.is_space() {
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
        prev.normalized() != next.normalized()
    }

    fn normalized(self) -> OpType {
        if self.is_space() {
            OpType::TypingFirstSpace
        } else {
            self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub op: OpType,
    pub starts_group: bool,
    pub closes_group: bool,
}

impl Mark {
    fn joining(op: OpType) -> Mark {
        Mark {
            op,
            starts_group: false,
            closes_group: false,
        }
    }

    fn starting(op: OpType) -> Mark {
        Mark {
            op,
            starts_group: true,
            closes_group: false,
        }
    }

    fn isolated() -> Mark {
        Mark {
            op: OpType::Other,
            starts_group: true,
            closes_group: true,
        }
    }
}

pub(crate) fn classify(prev: Option<(&Step, Mark)>, step: &Step) -> Mark {
    let Some((prev_step, prev_mark)) = prev else {
        return Mark {
            starts_group: true,
            ..classify_content(OpType::Other, step)
        };
    };
    let content = classify_content(prev_mark.op, step);
    let discontinuous = step.cursors_before != prev_step.cursors_after;
    Mark {
        starts_group: content.starts_group || prev_mark.closes_group || discontinuous,
        ..content
    }
}

fn classify_content(prev_op: OpType, step: &Step) -> Mark {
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
        closes_group: false,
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
