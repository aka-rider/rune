use rune_core::coords::DisplayRow;
use rune_md::snapshot::Direction;
use rune_tui::commands::document_edge_message;
use rune_tui::document::ReadOnly;
use rune_tui::focus::FocusTarget;
use rune_tui::keymap::{Command, Motion};

use super::{Violation, trunc};
use crate::snapshot::Snapshot;
use crate::step::{MsgTag, StepCtx};

pub fn nav_bounds(snap: &Snapshot) -> Option<Violation> {
    for &(doc, offset, on_char_boundary) in &snap.nav_places {
        let Some(&len) = snap.buffer_len_by_doc.get(&doc) else {
            continue;
        };
        if offset > len || !on_char_boundary {
            return Some(Violation::new(
                "NAV-BOUNDS",
                format!(
                    "nav place doc={doc:?} offset={offset} buffer len={len} \
                     on_char_boundary={on_char_boundary}"
                ),
            ));
        }
    }
    if snap.nav_current > snap.nav_places.len() {
        return Some(Violation::new(
            "NAV-BOUNDS",
            format!(
                "nav_current={} exceeds places.len()={}",
                snap.nav_current,
                snap.nav_places.len()
            ),
        ));
    }
    None
}

pub fn nav_progress(prev: &Snapshot, next: &Snapshot, ctx: &StepCtx) -> Option<Violation> {
    let MsgTag::Key {
        command:
            Some(Command::Motion(
                motion @ (Motion::LineDown | Motion::LineUp | Motion::PageDown | Motion::PageUp),
                _,
            )),
        ..
    } = &ctx.msg
    else {
        return None;
    };
    if prev.modal_open || prev.focus_target != FocusTarget::Editor || prev.active != next.active {
        return None;
    }
    let direction = match motion {
        Motion::LineUp | Motion::PageUp => Direction::Up,
        _ => Direction::Down,
    };
    let caret_moved = prev.cursors != next.cursors;
    let lone_editable_caret = prev.read_only == ReadOnly::No && prev.cursors.len() == 1;
    let shown = match (lone_editable_caret, motion) {
        (true, Motion::LineUp) => {
            caret_moved
                || (on_first_display_row(prev)
                    && (prev.focus_target != next.focus_target
                        || posted_edge_notice(prev, next, direction)))
        }
        (true, Motion::LineDown) => {
            caret_moved || (at_buffer_end(prev) && posted_edge_notice(prev, next, direction))
        }
        _ => {
            caret_moved
                || prev.painted.scroll_row != next.painted.scroll_row
                || prev.focus_target != next.focus_target
                || posted_edge_notice(prev, next, direction)
        }
    };
    if !shown {
        return Some(violation(
            prev,
            format!("{motion:?} changed nothing the user can see"),
        ));
    }
    let ([before], [after]) = (prev.cursors.as_slice(), next.cursors.as_slice()) else {
        return None;
    };
    let (from, to) = (before.position.get(), after.position.get());
    let backwards = match motion {
        Motion::LineDown | Motion::PageDown => to < from,
        _ => to > from,
    };
    if prev.read_only == ReadOnly::No && backwards {
        return Some(violation(
            prev,
            format!("{motion:?} moved the caret the other way, from {from} to {to}"),
        ));
    }
    None
}

fn on_first_display_row(snap: &Snapshot) -> bool {
    snap.caret_display_row == DisplayRow(0)
}

fn at_buffer_end(snap: &Snapshot) -> bool {
    snap.cursors
        .first()
        .is_some_and(|cursor| cursor.position.get() == snap.content.len())
}

fn posted_edge_notice(prev: &Snapshot, next: &Snapshot, end: Direction) -> bool {
    prev.message_posts != next.message_posts
        && next.newest_message.as_deref() == Some(document_edge_message(end))
}

fn violation(prev: &Snapshot, what: String) -> Violation {
    Violation::new(
        "NAV-PROGRESS",
        format!(
            "{what} (caret at {:?}, buffer len {}, {} lines); content={:?}",
            prev.cursors
                .iter()
                .map(|c| c.position.get())
                .collect::<Vec<_>>(),
            prev.content.len(),
            prev.line_count,
            trunc(&prev.content, 120)
        ),
    )
}
