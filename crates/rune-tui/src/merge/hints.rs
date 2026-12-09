use crate::binding::ESCAPE;
use crate::diff_view::keys::{DiffCommand, label_for as verb_key};
use crate::global::{GlobalCommand, label_for as global_key};

pub(crate) fn verb_hint() -> String {
    format!(
        "{} take disk · {} keep yours · {}/{} next/prev · {} close",
        verb_key(DiffCommand::TakeTheirs),
        verb_key(DiffCommand::TakeOurs),
        verb_key(DiffCommand::NextHunk),
        verb_key(DiffCommand::PrevHunk),
        ESCAPE.label(),
    )
}

pub(crate) fn finish_first_refusal() -> String {
    format!(
        "finish or close the merge first ({})",
        global_key(GlobalCommand::Merge)
    )
}

pub(crate) fn gate_open_status() -> String {
    format!(
        "all conflicts resolved — {} or {} completes the merge",
        global_key(GlobalCommand::Merge),
        ESCAPE.label()
    )
}

pub(crate) fn closed_by_undo() -> String {
    format!(
        "merge closed — undo removed the merged text; {} to merge again",
        global_key(GlobalCommand::Merge)
    )
}

pub(crate) fn rename_blocked() -> String {
    format!(
        "can't rename while merge is active — {} to exit",
        global_key(GlobalCommand::Merge)
    )
}

pub(crate) fn applied_hunk(ordinal: usize, total: usize) -> String {
    format!(
        "applied hunk {ordinal}/{total} — {} reverts to yours",
        verb_key(DiffCommand::TakeOurs)
    )
}

pub(crate) fn kept_yours() -> String {
    format!("kept yours — {} reopens", verb_key(DiffCommand::TakeOurs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verb_labels_follow_the_diff_table() {
        assert_eq!(verb_key(DiffCommand::TakeTheirs), "\u{21e7}\u{2318}Y");
        assert_eq!(verb_key(DiffCommand::TakeOurs), "\u{21e7}\u{2318}U");
        assert_eq!(verb_key(DiffCommand::NextHunk), "\u{21e7}\u{2318}J");
        assert_eq!(verb_key(DiffCommand::PrevHunk), "^K");
    }

    #[test]
    fn merge_messages_spell_escape_the_way_the_guard_does() {
        let escape = crate::guard::GUARD_CANCEL.key.label();
        assert!(verb_hint().contains(&format!("{escape} close")));
        assert!(gate_open_status().contains(&format!("or {escape} completes")));
    }
}
