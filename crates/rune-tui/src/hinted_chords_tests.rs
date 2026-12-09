use crate::diff_view::keys::DiffCommand;
use crate::find::bindings::{FindCommand, chip_command};
use crate::global::GlobalCommand;
use crate::keymap::Command;

fn assert_named(chord: String, what: &str) {
    assert!(
        !chord.is_empty(),
        "{what} is hinted but has no primary chord"
    );
}

#[test]
fn every_command_a_hint_or_message_names_has_a_primary_chord() {
    for cmd in [
        GlobalCommand::Save,
        GlobalCommand::Merge,
        GlobalCommand::ToggleReadOnly,
        GlobalCommand::FocusTitle,
        GlobalCommand::SearchNext,
    ] {
        assert_named(crate::global::label_for(cmd), &format!("{cmd:?}"));
    }
    assert_named(crate::keymap::label_for(Command::Copy), "Copy");
    for cmd in [
        FindCommand::Close,
        FindCommand::Commit,
        FindCommand::Alt,
        FindCommand::NextControl,
        FindCommand::Up,
        FindCommand::Down,
        FindCommand::PageDown,
        FindCommand::ToggleHistoryScope,
        FindCommand::ToggleThisFile,
        FindCommand::ToggleCase,
        FindCommand::ToggleWord,
        FindCommand::ToggleRegex,
        FindCommand::PrevControl,
    ] {
        assert_named(crate::find::bindings::label_for(cmd), &format!("{cmd:?}"));
    }
    for cmd in [
        DiffCommand::NextHunk,
        DiffCommand::PrevHunk,
        DiffCommand::TakeTheirs,
        DiffCommand::TakeOurs,
    ] {
        assert_named(crate::diff_view::keys::label_for(cmd), &format!("{cmd:?}"));
    }
}

#[test]
fn every_find_chip_maps_to_a_command_with_a_primary_chord() {
    use crate::find::ChipKind;
    for kind in [
        ChipKind::ThisFile,
        ChipKind::Case,
        ChipKind::Word,
        ChipKind::Regex,
        ChipKind::HistoryScope,
        ChipKind::ReplaceOne,
        ChipKind::ReplaceAll,
    ] {
        let chip = chip_command(kind);
        assert_named(crate::find::bindings::label_for(chip), &format!("{kind:?}"));
    }
}
