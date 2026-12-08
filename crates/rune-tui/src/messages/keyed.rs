use super::{MessageKey, Severity, post_keyed};
use crate::app::App;
use crate::document::DocumentId;

pub fn error_keyed(app: &mut App, key: MessageKey, text: impl Into<String>) {
    post_keyed(app, Severity::Error, text, Some(key));
}

pub fn history_loss(app: &mut App, severity: Severity, id: DocumentId, text: impl Into<String>) {
    post_keyed(app, severity, text, Some(MessageKey::HistoryLoss(id)));
}

pub fn history_loss_posted(app: &App, id: DocumentId) -> bool {
    app.messages
        .entries
        .iter()
        .any(|m| m.key == Some(MessageKey::HistoryLoss(id)))
}

pub fn supersede(app: &mut App, key: MessageKey) {
    for message in &mut app.messages.entries {
        if message.key == Some(key) {
            message.superseded = true;
        }
    }
}
