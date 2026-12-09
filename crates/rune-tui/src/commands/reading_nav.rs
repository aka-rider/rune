use rune_core::coords::{DisplayRow, VisualCol};
use rune_core::cursor::CursorSet;
use rune_md::snapshot::{CaretRows, Direction};
use rune_nav::{Ref, RefKind, UseRole};
use rune_syntax::element::ByteRange;

use crate::app::App;
use crate::commands::editor_exec::document_edge_message;
use crate::commands::nav_scroll;
use crate::document::Document;
use crate::keymap::{Command, Motion};
use crate::messages;
use crate::viewport::ScrollMode;

/// Pins at or above the top row, never below: a pivoted table has no caret
/// row on its continuation rows, and the row below them can lie past the
/// viewport's bottom.
fn pin_caret_to_first_visible_line(doc: &mut Document) {
    let view = doc.view();
    let offset =
        CaretRows::new(&view, doc.buffer()).at_or_above(doc.viewport.scroll_row, VisualCol(0));
    doc.move_cursors_closing_undo_group(CursorSet::new(offset.get()));
}

pub fn intercept(app: &mut App, command: Command) -> bool {
    if !app.active_doc().is_read_only() {
        return false;
    }

    match command {
        Command::Indent => {
            focus_link(app, LinkStep::Next);
            return true;
        }
        Command::Outdent => {
            focus_link(app, LinkStep::Prev);
            return true;
        }
        Command::Motion(Motion::MatchBracket, _) => {
            let read_only = app.active_doc().read_only;
            app.refuse_if_read_only(read_only);
            return true;
        }
        _ => {}
    }

    let page = nav_scroll::page_step(app.active_doc()).get() as isize;
    let (direction, scroll) = match command {
        Command::Motion(Motion::LineDown, _) => (Direction::Down, Scroll::Rows(1)),
        Command::Motion(Motion::LineUp, _) => {
            if app.active_doc().viewport.scroll_row == DisplayRow(0) {
                messages::info(app, document_edge_message(Direction::Up));
                return true;
            }
            (Direction::Up, Scroll::Rows(-1))
        }
        Command::Motion(Motion::CharLeft | Motion::WordLeft | Motion::PageUp, _) => {
            (Direction::Up, Scroll::Rows(-page))
        }
        Command::Motion(Motion::CharRight | Motion::WordRight | Motion::PageDown, _) => {
            (Direction::Down, Scroll::Rows(page))
        }
        Command::Motion(Motion::LineStart | Motion::DocStart, _) => (Direction::Up, Scroll::Top),
        Command::Motion(Motion::LineEnd | Motion::DocEnd, _) => (Direction::Down, Scroll::Bottom),
        _ => return false,
    };
    let doc = app.active_doc_mut();
    let before = doc.viewport.scroll_row;
    match scroll {
        Scroll::Rows(rows) => nav_scroll::scroll_lines(doc, rows),
        Scroll::Top => nav_scroll::scroll_to_document_top(doc),
        Scroll::Bottom => nav_scroll::scroll_to_document_bottom(doc),
    }
    let scrolled = doc.viewport.scroll_row != before;
    pin_caret_to_first_visible_line(doc);
    if !scrolled {
        messages::info(app, document_edge_message(direction));
    }
    true
}

enum Scroll {
    Rows(isize),
    Top,
    Bottom,
}

#[derive(Clone, Copy)]
enum LinkStep {
    Next,
    Prev,
}

fn link_sites(catalogue: &[Ref]) -> impl Iterator<Item = ByteRange> + '_ {
    catalogue.iter().filter_map(|r| match &r.kind {
        RefKind::Use {
            role: UseRole::Link,
            ..
        } => Some(r.site),
        _ => None,
    })
}

fn focus_link(app: &mut App, step: LinkStep) {
    let doc = app.active_doc();
    let bound = doc.reading_link_focus.map(|site| site.start);
    let caret = doc.cursors().primary().position.get();
    let sites: Vec<ByteRange> = link_sites(&doc.catalogue).collect();

    let target = match step {
        LinkStep::Next => {
            let after = bound.unwrap_or(caret);
            let inclusive = bound.is_none();
            sites
                .iter()
                .find(|site| {
                    if inclusive {
                        site.start >= after
                    } else {
                        site.start > after
                    }
                })
                .or_else(|| sites.first())
        }
        LinkStep::Prev => {
            let before = bound.unwrap_or(caret);
            sites
                .iter()
                .rev()
                .find(|site| site.start < before)
                .or_else(|| sites.last())
        }
    };
    let Some(&site) = target else { return };

    let doc = app.active_doc_mut();
    doc.reading_link_focus = Some(site);
    doc.move_cursors_closing_undo_group(CursorSet::new(site.start));
    doc.viewport.mode = ScrollMode::EnsureVisible;
}
