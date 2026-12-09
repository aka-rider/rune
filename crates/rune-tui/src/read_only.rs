use crate::app::App;
use crate::messages;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOnly {
    No,
    /// The user asked for reading view — the same chord returns it,
    /// with the document's journal, `db` binding, and unsaved bytes intact.
    Reading,
    /// No editable form exists: the Help tab, the error banner, an image
    /// document. Nothing can toggle it back — only a mint site sets it.
    Always,
}

impl ReadOnly {
    pub fn reading_message() -> String {
        format!(
            "reading view — {} to edit",
            crate::global::label_for(crate::global::GlobalCommand::ToggleReadOnly)
        )
    }

    pub fn editing_message() -> String {
        "editing view".to_string()
    }

    pub fn refusal_message(&self) -> Option<String> {
        match self {
            ReadOnly::No => None,
            ReadOnly::Reading => Some(Self::reading_message()),
            ReadOnly::Always => Some("this document is read-only".to_string()),
        }
    }
}

impl App {
    pub fn refuse_if_read_only(&mut self, read_only: ReadOnly) -> bool {
        let Some(message) = read_only.refusal_message() else {
            return false;
        };
        messages::warn(self, message);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::global::{GlobalCommand, label_for};

    #[test]
    fn reading_refusal_names_the_chord_that_leaves_reading_view() {
        let chord = label_for(GlobalCommand::ToggleReadOnly);
        assert_eq!(
            ReadOnly::Reading.refusal_message(),
            Some(format!("reading view — {chord} to edit"))
        );
        assert_eq!(chord, "^\u{21e7}P");
        assert_eq!(
            ReadOnly::reading_message(),
            format!("reading view — {chord} to edit")
        );
    }

    #[test]
    fn a_writable_document_has_no_refusal() {
        assert_eq!(ReadOnly::No.refusal_message(), None);
    }
}
