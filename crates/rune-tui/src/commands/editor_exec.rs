use crate::app::App;
use crate::commands::nav_scroll::Vertical;
use crate::commands::{
    clipboard, edit, edit_lines, edit_lines_move, edit_newline, multi, nav, nav_line, nav_scroll,
    reading_nav, wrap,
};
use crate::focus::{self, FocusTarget};
use crate::keymap::{self, Command, Extend, Motion, QuitKey};
use crate::messages;
use crate::navigate;
use crate::pane;
use crate::pane_refusal::{registry_refusal, report_refusal};
use crate::registry::CommandId;
use crate::runtime::{Effects, PasteTarget};
use crate::save;
use rune_md::snapshot::Direction;

pub(crate) fn run(
    app: &mut App,
    command: Command,
    quit_key: Option<QuitKey>,
    effects: &mut Effects,
) -> keymap::KeyOutcome {
    if reading_nav::intercept(app, command) {
        return keymap::KeyOutcome::Consumed;
    }

    if let Some(reason) = registry_refusal(app, CommandId::Editor(command)) {
        report_refusal(app, reason);
        return keymap::KeyOutcome::Consumed;
    }

    match command {
        Command::Motion(Motion::CharLeft, extend) => nav::char_left(app.active_doc_mut(), extend),
        Command::Motion(Motion::CharRight, extend) => nav::char_right(app.active_doc_mut(), extend),
        Command::Motion(Motion::LineUp, Extend::No) => {
            if nav_scroll::line_up(app.active_doc_mut(), Extend::No) == Vertical::Edge {
                up_into_the_title(app);
            }
        }
        Command::Motion(Motion::LineUp, Extend::Yes) => {
            let outcome = nav_scroll::line_up(app.active_doc_mut(), Extend::Yes);
            past_the_last_row(app, outcome, Direction::Up, Extend::Yes);
        }
        Command::Motion(Motion::LineDown, extend) => {
            let outcome = nav_scroll::line_down(app.active_doc_mut(), extend);
            past_the_last_row(app, outcome, Direction::Down, extend);
        }
        Command::Motion(Motion::WordLeft, extend) => nav::word_left(app.active_doc_mut(), extend),
        Command::Motion(Motion::WordRight, extend) => nav::word_right(app.active_doc_mut(), extend),
        Command::Motion(Motion::LineStart, extend) => {
            nav_line::line_start(app.active_doc_mut(), extend)
        }
        Command::Motion(Motion::LineEnd, extend) => {
            nav_line::line_end(app.active_doc_mut(), extend)
        }
        Command::Motion(Motion::DocStart, extend) => nav::doc_start(app.active_doc_mut(), extend),
        Command::Motion(Motion::DocEnd, extend) => nav::doc_end(app.active_doc_mut(), extend),
        Command::Motion(Motion::PageUp, extend) => {
            let outcome = nav_scroll::page_up(app.active_doc_mut(), extend);
            past_the_last_row(app, outcome, Direction::Up, extend);
        }
        Command::Motion(Motion::PageDown, extend) => {
            let outcome = nav_scroll::page_down(app.active_doc_mut(), extend);
            past_the_last_row(app, outcome, Direction::Down, extend);
        }
        Command::Motion(Motion::MatchBracket, extend) => {
            nav::match_bracket(app.active_doc_mut(), extend)
        }
        Command::SelectAll => nav::select_all(app.active_doc_mut()),
        Command::ScrollLineUp => nav_scroll::scroll_line_up(app.active_doc_mut()),
        Command::ScrollLineDown => nav_scroll::scroll_line_down(app.active_doc_mut()),
        Command::ScrollHalfPageUp => nav_scroll::scroll_half_page_up(app.active_doc_mut()),
        Command::ScrollHalfPageDown => nav_scroll::scroll_half_page_down(app.active_doc_mut()),
        Command::CentreCursor => nav_scroll::centre_cursor(app.active_doc_mut()),
        Command::CursorToTop => nav_scroll::cursor_to_top(app.active_doc_mut()),
        Command::CursorToBottom => nav_scroll::cursor_to_bottom(app.active_doc_mut()),
        Command::ToggleWordWrap => wrap::toggle(app),
        Command::DeleteLeft => edit::delete_left(app, app.active),
        Command::DeleteRight => edit::delete_right(app, app.active),
        Command::DeleteWordLeft => edit::delete_word_left(app, app.active),
        Command::DeleteWordRight => edit::delete_word_right(app, app.active),
        Command::DeleteLine => edit_lines::delete_line(app, app.active),
        Command::Indent => edit_lines::indent(app, app.active),
        Command::Outdent => edit_lines::outdent(app, app.active),
        Command::NewlinePlain => edit_newline::newline_plain(app, app.active),
        Command::MoveLineUp => edit_lines_move::move_line_up(app, app.active),
        Command::MoveLineDown => edit_lines_move::move_line_down(app, app.active),
        Command::CloneLineUp => edit_lines_move::clone_line_up(app, app.active),
        Command::CloneLineDown => edit_lines_move::clone_line_down(app, app.active),
        Command::AddCursorAbove => {
            if multi::add_cursor_above(app.active_doc_mut()) == Vertical::Edge {
                messages::info(app, document_edge_message(Direction::Up));
            }
        }
        Command::AddCursorBelow => {
            if multi::add_cursor_below(app.active_doc_mut()) == Vertical::Edge {
                messages::info(app, document_edge_message(Direction::Down));
            }
        }
        Command::Undo => edit::undo(app, app.active),
        Command::Redo => edit::redo(app, app.active),
        Command::Copy => clipboard::copy(app, app.active, effects),
        Command::Cut => clipboard::cut(app, app.active, effects),
        Command::Paste => clipboard::paste(effects, PasteTarget::Document(app.active)),
        Command::Save => {
            let _ = save::trigger_save(
                app,
                app.active,
                save::SaveMode::Normal,
                save::SaveOrigin::Interactive,
                effects,
            );
        }
        Command::FollowLink => navigate::follow(app, effects),
        Command::Reload => {
            crate::graphics::reload_image(app, app.active, effects);
            crate::graphics::reload_embeds(app, app.active, effects);
        }
        Command::QuitConfirm => {
            if let Some(quit_key) = quit_key {
                pane::handle_quit_key(app, quit_key, effects);
            }
        }
    }
    keymap::KeyOutcome::Consumed
}

/// With no caret row left that way, the cursors go to the document's edge;
/// once they are there, a message says so.
fn past_the_last_row(app: &mut App, outcome: Vertical, direction: Direction, extend: Extend) {
    if outcome == Vertical::Moved {
        return;
    }
    if nav_scroll::to_document_edge(app.active_doc_mut(), extend, direction) == Vertical::Edge {
        messages::info(app, document_edge_message(direction));
    }
}

/// Up past the first row hands focus to the title; where the title cannot
/// take it and nothing said why, a message says the document starts here.
pub(crate) fn up_into_the_title(app: &mut App) {
    let posts = messages::posts(app);
    app.focus_title();
    if focus::target(app) != FocusTarget::Title && messages::posts(app) == posts {
        messages::info(app, document_edge_message(Direction::Up));
    }
}

pub fn document_edge_message(direction: Direction) -> &'static str {
    match direction {
        Direction::Up => "Start of document",
        Direction::Down => "End of document",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::commands::test_support::selecting;
    use crate::document::ReadOnly;
    use crate::keymap::{KeyCode, KeyInput, Mods};
    use rune_core::buffer::Buffer;
    use rune_core::cursor::CursorSet;
    use rune_vfs::Mem;
    use std::sync::Arc;

    fn app_with(content: &str) -> App {
        let mut app = App::new(Buffer::new(content), None, Arc::new(Mem::new()), None);
        let id = app.active;
        app.doc_mut(id).expect("doc").viewport.set_size(80, 23);
        app
    }

    fn ctrl(ch: char) -> KeyInput {
        KeyInput {
            code: KeyCode::Char(ch),
            mods: Mods {
                ctrl: true,
                ..Mods::NONE
            },
        }
    }

    #[test]
    fn ctrl_x_cuts_the_selection_through_the_real_dispatch_seam() {
        let mut app = app_with("hello world");
        let id = app.active;
        selecting(&mut app, id, 0, 5);
        let mut effects = Effects::default();

        crate::dispatch::handle_key(&mut app, ctrl('x'), &mut effects);

        assert_eq!(app.doc(id).expect("doc").buffer().content(), " world");
        assert!(
            !effects.raw_bytes().is_empty(),
            "^X must still write the cut text to the system clipboard"
        );
    }

    #[test]
    fn ctrl_v_reaches_paste_through_the_real_dispatch_seam() {
        let mut app = app_with("hello");
        let mut effects = Effects::default();

        crate::dispatch::handle_key(&mut app, ctrl('v'), &mut effects);

        assert_eq!(
            effects.cmds.len(),
            1,
            "^V must spawn exactly one pbpaste read"
        );
    }

    fn pressed_with_cursors_at(content: &str, positions: &[usize], code: KeyCode) -> Vec<usize> {
        let mut app = app_with(content);
        let id = app.active;
        let doc = app.doc_mut(id).expect("doc");
        doc.viewport.set_size(80, 5);
        doc.move_cursors_closing_undo_group(CursorSet::new_from_positions(positions));
        let mut effects = Effects::default();

        crate::dispatch::handle_key(
            &mut app,
            KeyInput {
                code,
                mods: Mods::NONE,
            },
            &mut effects,
        );

        let doc = app.doc(id).expect("doc");
        doc.cursors()
            .all()
            .iter()
            .map(|c| c.position.get())
            .collect()
    }

    fn numbered_lines() -> String {
        (0..30).map(|n| format!("line {n:02}\n")).collect()
    }

    #[test]
    fn page_up_leaves_a_cursor_on_the_first_page_where_it_is_while_the_others_page() {
        let content = numbered_lines();
        let on_line = |n: usize| n * 8 + 3;

        let after = pressed_with_cursors_at(&content, &[on_line(0), on_line(20)], KeyCode::PageUp);

        assert_eq!(after, vec![on_line(0), 16 * 8]);
    }

    #[test]
    fn page_down_sends_a_cursor_on_the_last_line_to_the_end_while_the_others_page() {
        let content = numbered_lines();
        let on_line = |n: usize| n * 8 + 3;

        let after =
            pressed_with_cursors_at(&content, &[on_line(10), on_line(29)], KeyCode::PageDown);

        assert_eq!(after, vec![14 * 8, content.len()]);
    }
    #[test]
    fn paste_on_a_read_only_document_refuses_up_front_and_spawns_no_cmd() {
        let mut app = app_with("hello");
        let id = app.active;
        app.doc_mut(id).expect("doc").read_only = ReadOnly::Always;

        let mut effects = Effects::default();
        let _ = run(&mut app, Command::Paste, None, &mut effects);

        assert!(
            effects.cmds.is_empty(),
            "a refused paste must never spawn the pbpaste read"
        );
        assert_eq!(
            crate::messages::newest_text(&app),
            ReadOnly::Always.refusal_message().as_deref()
        );
    }
}
