mod doc;
mod keyed;
mod render;

use std::num::NonZeroUsize;
use std::time::Duration;

use ratatui::layout::Rect;
use rune_core::buffer::Buffer;
use rune_core::coords::DisplayRow;

use crate::app::App;
use crate::commands::clipboard::{extract_copy_text, write_to_clipboard_or_report};
use crate::commands::mouse::{WHEEL_ROWS, extend_drag_cursor, place_click_cursor};
use crate::commands::mouse_hit::hit_test;
use crate::document::{Document, DocumentId, ReadOnly};
use crate::focus::{self, FocusTarget};
use crate::keymap::{Command, KeyCode, KeyInput};
use crate::pane::Pane;
use crate::pointer::{Drag, MouseButton, MouseInput, MouseKind};
use crate::runtime::Effects;

use doc::{rebuild_doc, sanitize};

pub use keyed::{error_keyed, history_loss, history_loss_posted, supersede};
pub use render::draw;

const MAX_ENTRIES: usize = 200;

const EMPTY_TEXT: &str = "\u{b7} no messages";

pub const AUTO_COLLAPSE: Duration = Duration::from_secs(5);

/// Error is a real failure: an I/O error, a store failure, corrupt or unreadable
/// data, a broken internal invariant, or a disk, link or store condition the
/// user may need to act on. Warn is a refusal: rune could not or would not do
/// what the user asked, by design (read-only, nothing to undo, no match, an
/// invalid or taken name, already in progress, a limit, an unbound key). Info
/// is status about something that happened: saved, recovered, replaced N.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warn,
    Error,
}

impl Severity {
    fn glyph(self) -> &'static str {
        match self {
            Severity::Error => "\u{26a0} ",
            Severity::Warn => "! ",
            Severity::Info => "\u{b7} ",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKey {
    JournalLag(DocumentId),
    HistoryLoss(DocumentId),
}

pub struct Message {
    pub severity: Severity,
    pub text: String,
    pub count: NonZeroUsize,
    posted: u64,
    key: Option<MessageKey>,
    superseded: bool,
}

pub struct MessageLog {
    entries: Vec<Message>,
    doc: Document,
    ranges: Vec<(std::ops::Range<usize>, Severity)>,
    open: bool,
    armed: Option<crate::generation::MessagesCollapseGen>,
    generation: crate::generation::GenCounter<crate::generation::MessagesCollapse>,
    pinned: bool,
    posts: u64,
}

impl MessageLog {
    pub fn new() -> MessageLog {
        let mut doc = Document::new(Buffer::new(EMPTY_TEXT));
        doc.read_only = ReadOnly::Always;
        doc.focused = false;
        MessageLog {
            entries: Vec::new(),
            doc,
            ranges: Vec::new(),
            open: false,
            armed: None,
            generation: crate::generation::GenCounter::default(),
            pinned: true,
            posts: 0,
        }
    }
}

impl Default for MessageLog {
    fn default() -> MessageLog {
        MessageLog::new()
    }
}

fn is_newest(app: &App, severity: Severity, sanitized: &str, key: Option<MessageKey>) -> bool {
    newest(app).is_some_and(|m| m.severity == severity && m.text == sanitized && m.key == key)
}

pub fn post(app: &mut App, severity: Severity, text: impl Into<String>) {
    post_keyed(app, severity, text, None);
}

fn post_keyed(app: &mut App, severity: Severity, text: impl Into<String>, key: Option<MessageKey>) {
    let text = sanitize(&text.into());
    if is_newest(app, severity, &text, key) {
        if let Some(newest) = app.messages.entries.last_mut() {
            newest.count = newest.count.saturating_add(1);
            newest.posted = app.messages.posts.wrapping_add(1);
            newest.superseded = false;
        }
    } else {
        app.messages.entries.push(Message {
            severity,
            text,
            count: NonZeroUsize::MIN,
            posted: app.messages.posts.wrapping_add(1),
            key,
            superseded: false,
        });
        if app.messages.entries.len() > MAX_ENTRIES {
            let overflow = app.messages.entries.len() - MAX_ENTRIES;
            app.messages.entries.drain(0..overflow);
        }
    }
    app.messages.posts = app.messages.posts.wrapping_add(1);
    rebuild_doc(app);
    app.messages.open = true;
    app.messages.armed = None;
    app.messages.pinned = true;
}

pub fn info(app: &mut App, text: impl Into<String>) {
    post(app, Severity::Info, text);
}

pub fn warn(app: &mut App, text: impl Into<String>) {
    post(app, Severity::Warn, text);
}

pub fn error(app: &mut App, text: impl Into<String>) {
    post(app, Severity::Error, text);
}

pub fn toggle(app: &mut App, effects: &mut Effects) {
    if !app.messages.open {
        app.messages.open = true;
        focus(app, effects);
    } else if app.focus() == Pane::Messages {
        collapse(app);
        app.set_focus_pane(Pane::Editor, effects).ignore_refused();
    } else {
        focus(app, effects);
    }
}

fn focus(app: &mut App, effects: &mut Effects) {
    app.messages.armed = None;
    app.set_focus_pane(Pane::Messages, effects).ignore_refused();
}

pub fn collapse(app: &mut App) {
    app.messages.open = false;
    app.messages.armed = None;
}

pub(crate) fn refresh_focused_flag(app: &mut App) {
    app.messages.doc.focused = app.focus() == Pane::Messages;
}

pub fn is_open(app: &App) -> bool {
    app.messages.open
}

pub fn doc(app: &App) -> &Document {
    &app.messages.doc
}

pub fn doc_mut(app: &mut App) -> &mut Document {
    &mut app.messages.doc
}

pub fn newest(app: &App) -> Option<&Message> {
    app.messages.entries.last()
}

pub fn newest_text(app: &App) -> Option<&str> {
    newest(app).map(|m| m.text.as_str())
}

pub fn posts(app: &App) -> u64 {
    app.messages.posts
}

pub fn errors_since(app: &App, posts_mark: u64) -> Vec<&str> {
    log(app)
        .iter()
        .filter(|m| m.severity == Severity::Error && !m.superseded && m.posted > posts_mark)
        .map(|m| m.text.as_str())
        .collect()
}

pub fn problems_since(app: &App, posts_mark: u64) -> Vec<&str> {
    log(app)
        .iter()
        .filter(|m| m.severity != Severity::Info && !m.superseded && m.posted > posts_mark)
        .map(|m| m.text.as_str())
        .collect()
}

pub fn problems(app: &App) -> Vec<&str> {
    log(app)
        .iter()
        .filter(|m| m.severity != Severity::Info && !m.superseded)
        .map(|m| m.text.as_str())
        .collect()
}

pub fn log(app: &App) -> &[Message] {
    &app.messages.entries
}

pub fn log_text(app: &App) -> String {
    log(app)
        .iter()
        .map(|m| m.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn content_rows(app: &App, frame_height: u16) -> u16 {
    let total = app
        .messages
        .doc
        .view
        .as_ref()
        .map_or(0, |v| v.display.total_rows());
    let cap = ((frame_height as usize) * 2 / 5).max(1);
    total.min(cap).max(1) as u16
}

pub fn height(app: &App, frame_height: u16) -> u16 {
    if !app.messages.open {
        return 0;
    }
    content_rows(app, frame_height) + 1
}

pub fn sync(app: &mut App, width: u16, frame_height: u16) {
    if !app.messages.open {
        return;
    }
    app.messages.doc.viewport.width = width;
    let view = app.messages.doc.sync();
    app.messages.doc.view = Some(view);
    let height = content_rows(app, frame_height);
    app.messages.doc.viewport.height = height;
    if app.messages.pinned {
        let total_rows = app
            .messages
            .doc
            .view
            .as_ref()
            .map_or(0, |v| v.display.total_rows());
        app.messages.doc.viewport.scroll_row =
            DisplayRow(total_rows.saturating_sub(height as usize));
    }
}

fn page_amount(app: &App) -> isize {
    app.messages.doc.viewport.height.max(1) as isize
}

fn scroll(app: &mut App, delta: isize) {
    app.messages.pinned = false;
    let max_row = app
        .messages
        .doc
        .view
        .as_ref()
        .map(|v| DisplayRow(v.display.total_rows().saturating_sub(1)));
    let scroll_row = app.messages.doc.viewport.scroll_row;
    app.messages.doc.viewport.scroll_row = if delta >= 0 {
        let next = scroll_row + delta as usize;
        match max_row {
            Some(max_row) => next.min(max_row),
            None => next,
        }
    } else {
        scroll_row - (-delta) as usize
    };
}

pub fn handle_key(app: &mut App, key: KeyInput, effects: &mut Effects) -> bool {
    match key.code {
        KeyCode::Escape => {
            collapse(app);
            app.set_focus_pane(Pane::Editor, effects).ignore_refused();
            true
        }
        KeyCode::Up => {
            scroll(app, -1);
            true
        }
        KeyCode::Down => {
            scroll(app, 1);
            true
        }
        KeyCode::PageUp => {
            scroll(app, -page_amount(app));
            true
        }
        KeyCode::PageDown => {
            scroll(app, page_amount(app));
            true
        }
        _ if crate::keymap::resolve(key) == Some(Command::Copy) => {
            copy_selection(app, effects);
            true
        }
        _ => false,
    }
}

pub fn should_arm_auto_collapse(app: &App) -> bool {
    app.messages.open
        && app.messages.armed.is_none()
        && focus::target(app) != FocusTarget::Messages
        && !app.messages.doc.cursors().primary().has_selection()
        && !matches!(newest(app), Some(m) if m.severity == Severity::Error)
}

pub fn arm_auto_collapse(app: &mut App) -> crate::generation::MessagesCollapseGen {
    let generation = app.messages.generation.mint();
    app.messages.armed = Some(generation);
    generation
}

pub fn is_armed(app: &App, generation: crate::generation::MessagesCollapseGen) -> bool {
    app.messages.armed == Some(generation)
}

pub fn is_collapse_armed(app: &App) -> bool {
    app.messages.armed.is_some()
}

fn pane_rect(app: &App) -> Option<Rect> {
    let area = app.frame_area();
    crate::layout::geometry(area, app).messages
}

fn relative(app: &App, input: MouseInput) -> Option<(u16, u16)> {
    let rect = pane_rect(app)?;
    let rel_row = input.row.checked_sub(rect.y)?;
    if rel_row == 0 || rel_row >= rect.height {
        return None;
    }
    let col = input.column.saturating_sub(rect.x);
    Some((rel_row - 1, col))
}

pub fn mouse(app: &mut App, input: MouseInput, effects: &mut Effects) {
    match input.kind {
        MouseKind::ScrollUp => scroll(app, -WHEEL_ROWS),
        MouseKind::ScrollDown => scroll(app, WHEEL_ROWS),
        MouseKind::Down(MouseButton::Left) => mouse_down(app, input, effects),
        MouseKind::Drag(MouseButton::Left) => mouse_drag(app, input),
        MouseKind::Up(MouseButton::Left) => copy_selection(app, effects),
        _ => {}
    }
}

fn mouse_down(app: &mut App, input: MouseInput, effects: &mut Effects) {
    focus(app, effects);
    if app.focus() != Pane::Messages {
        return;
    }
    let Some((row, col)) = relative(app, input) else {
        return;
    };
    let Some((offset, desired_col)) = hit_test(app, &app.messages.doc, row, col) else {
        return;
    };

    let now = app.clock.now();
    let count = app.pointer.register_click(now, input.column, input.row);

    if place_click_cursor(&mut app.messages.doc, offset, desired_col, count) {
        app.pointer.drag = Some(Drag::Text {
            anchor: offset,
            pane: Pane::Messages,
        });
    } else {
        app.pointer.drag = None;
    }
}

fn mouse_drag(app: &mut App, input: MouseInput) {
    let Some(Drag::Text {
        anchor,
        pane: Pane::Messages,
    }) = app.pointer.drag
    else {
        return;
    };
    let Some((row, col)) = relative(app, input) else {
        return;
    };
    let Some((offset, desired_col)) = hit_test(app, &app.messages.doc, row, col) else {
        return;
    };
    extend_drag_cursor(&mut app.messages.doc, anchor, offset, desired_col);
}

fn copy_selection(app: &mut App, effects: &mut Effects) {
    if !app.messages.doc.cursors().primary().has_selection() {
        return;
    }
    let text = extract_copy_text(app.messages.doc.buffer(), app.messages.doc.cursors());
    write_to_clipboard_or_report(app, &text, effects);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;

    use rune_core::buffer::Buffer;
    use rune_vfs::Mem;

    use super::*;

    fn app_with_messages_open() -> App {
        let mut app = App::new(Buffer::new("hello"), None, Arc::new(Mem::new()), None);
        app.frame = Some(crate::app::FrameSize::new(120, 34));
        info(&mut app, "seed a message so the pane has content");
        app
    }

    #[test]
    fn a_click_with_a_vetoed_focus_transition_never_selects_text() {
        let mut app = app_with_messages_open();
        app.focus_title();
        app.title.set_text("bad/name");
        assert_eq!(app.focus(), Pane::Title, "test setup: title holds focus");
        app.sync_view();
        let area = app.frame_area();
        let rect = crate::layout::geometry(area, &app)
            .messages
            .expect("test setup: the messages pane must be painted this frame");

        let mut effects = Effects::default();
        mouse(
            &mut app,
            MouseInput {
                kind: MouseKind::Down(MouseButton::Left),
                column: rect.x,
                row: rect.y + 1,
                shift: false,
                alt: false,
                ctrl: false,
            },
            &mut effects,
        );

        assert_eq!(
            app.focus(),
            Pane::Title,
            "the invalid name must keep vetoing the transition"
        );
        assert!(
            app.pointer.drag.is_none(),
            "a click that never focused the pane must not latch a drag"
        );
        assert!(
            !app.messages.doc.cursors().primary().has_selection(),
            "a click that never focused the pane must not place a selection"
        );
    }

    #[test]
    fn scrolling_before_the_log_view_is_synced_is_unclamped() {
        let mut app = App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);
        assert!(
            app.messages.doc.view.is_none(),
            "test setup: the log view is never synced"
        );
        scroll(&mut app, 1_000_000);
        assert_eq!(
            app.messages.doc.viewport.scroll_row,
            DisplayRow(1_000_000),
            "with no known row count, a scroll must not be clamped to any ceiling"
        );
    }
}
