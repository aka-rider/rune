//! `PANE-NO-BLEED` — the rule the `UNDO-TOTAL`/`REDO-TOTAL` harness fix
//! (`driver.rs::restore_editor_focus`) rests on, pinned as an invariant so
//! a future regression bleeding an unfocused pane's keystroke into the
//! document as an invisible edit is caught by the fuzzer instead of
//! landing silently. Needs `StepCtx.msg` (L2): a keystroke aimed at
//! chrome — the Explorer or the Open Tabs pane, with no modal capturing it
//! first — must never mutate the active document behind it.

use ratatui::layout::Rect;
use rune_tui::focus::FocusTarget;
use rune_tui::pane::Pane;

use super::{Violation, trunc};
use crate::snapshot::Snapshot;
use crate::step::{MsgTag, StepCtx};

/// Fires when, on a `MsgTag::Key` step, `prev` had no modal up, focus
/// somewhere other than `Pane::Editor`, and the SAME active document
/// before and after — yet that document's `content`/`version`/
/// `journal_len` changed anyway.
///
/// The `prev.active == next.active` guard is what keeps this free of
/// false positives: every non-editor key path that DOES change what a
/// `Snapshot` observes also changes the active document (Explorer `Enter`
/// opening a file via `workspace::open_path`; Tabs `Enter` via
/// `switch_to`; `^w` closing the active tab via `close_now`) — this
/// checker simply never fires on those, because it's scoped to the
/// no-active-document-change case. The paths that keep the active
/// document unchanged (a focus/toggle chord, a quit chord, a failed
/// open posting a message, `^w` arming the Guard, closing a
/// non-active tab) never touch a buffer byte either, so they're silent
/// here too. The one exception is the save chord, global by design so it
/// keeps working while chrome holds focus: a save strips trailing
/// whitespace as journaled buffer edits before it captures content. A step
/// is exempt only when every journal entry it appended is a freshly
/// appended `StripTrailingWhitespace` at the tip, so a stray key bleeding
/// into the buffer from chrome is still caught whichever chord produced
/// it.
///
/// Scoped to `MsgTag::Key` deliberately: `Msg::Paste`/`Msg::ClipboardRead`
/// route by live focus/captured target (which may land in the title, not
/// `app.active`, since the title routing work), and the driver synthesizes
/// `ClipboardRead` unprompted — async replies are out of this invariant's
/// domain, same reasoning as `paste_verbatim`'s own module docs.
pub fn pane_no_bleed(prev: &Snapshot, next: &Snapshot, ctx: &StepCtx) -> Option<Violation> {
    if !matches!(ctx.msg, MsgTag::Key { .. }) {
        return None;
    }
    if prev.modal_open || prev.focus == Pane::Editor {
        return None;
    }
    if owns_keystroke(prev.focus_target) {
        return None;
    }
    if prev.active != next.active || appended_only_strips(prev, next) {
        return None;
    }
    let content_changed = prev.content != next.content;
    let version_changed = prev.version != next.version;
    let journal_changed = prev.journal_len != next.journal_len;
    if !content_changed && !version_changed && !journal_changed {
        return None;
    }
    Some(Violation::new(
        "PANE-NO-BLEED",
        format!(
            "a key aimed at {:?} (no modal up, active document unchanged) mutated the \
             document: content {:?} -> {:?}, version {} -> {}, journal_len {} -> {}",
            prev.focus,
            trunc(&prev.content, 80),
            trunc(&next.content, 80),
            prev.version,
            next.version,
            prev.journal_len,
            next.journal_len
        ),
    ))
}

pub fn overlay_title_exclusive(
    prev: &Snapshot,
    next: &Snapshot,
    ctx: &StepCtx,
) -> Option<Violation> {
    let user_input = matches!(ctx.msg, MsgTag::Key { .. } | MsgTag::Mouse(_));
    if !user_input
        && prev.focus_target != FocusTarget::Find
        && next.focus_target == FocusTarget::Find
    {
        return Some(Violation::new(
            "OVERLAY-TITLE-EXCLUSIVE",
            format!(
                "the find panel took the keyboard from {:?} on a {:?} step, which no user \
                 input asked for",
                prev.focus_target, ctx.msg
            ),
        ));
    }
    if next.focus != Pane::Title {
        return None;
    }
    if !owns_keystroke(next.focus_target) {
        return None;
    }
    Some(Violation::new(
        "OVERLAY-TITLE-EXCLUSIVE",
        format!(
            "the title holds focus while {:?} owns the keystroke",
            next.focus_target
        ),
    ))
}

/// Whether an overlay, rather than the pane painted under it, is the thing
/// the keystroke was routed to. Exhaustive so a newly reachable
/// `FocusTarget` must be classified here rather than silently defaulting.
fn owns_keystroke(target: FocusTarget) -> bool {
    match target {
        FocusTarget::Find | FocusTarget::FileSearch | FocusTarget::Palette => true,
        FocusTarget::Explorer
        | FocusTarget::Tabs
        | FocusTarget::Editor
        | FocusTarget::Title
        | FocusTarget::Messages => false,
    }
}

fn landed_at_tip(next: &Snapshot) -> bool {
    next.journal_len == next.journal_pos
}

fn appended_only_strips(prev: &Snapshot, next: &Snapshot) -> bool {
    let Some(appended) = next.journal_pos.checked_sub(prev.journal_pos) else {
        return false;
    };
    appended >= 1 && landed_at_tip(next) && next.journal_tip_strip_run >= appended
}

/// True when `inner` lies entirely inside `outer`. A zero-area `inner` is
/// the placeholder every collapsed pane rect uses (`layout::geometry` hands
/// back `Rect::new(0, 0, 0, 0)` for a section that isn't shown) and is
/// nowhere, not somewhere out of bounds — a plain corner comparison would
/// only pass it by the coincidence of `outer` itself starting at the
/// origin, so it is excluded from the containment check outright rather
/// than relying on that coincidence.
fn within(inner: Rect, outer: Rect) -> bool {
    if inner.width == 0 || inner.height == 0 {
        return true;
    }
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

/// True when `a` and `b` overlap. A zero-area rect never overlaps anything
/// — it is nowhere, not somewhere on top of another pane — so this must be
/// checked ahead of `Rect::intersects`, which (like `within`) only treats a
/// zero-area rect at the origin as harmless by coincidence.
fn overlaps(a: Rect, b: Rect) -> bool {
    if a.width == 0 || a.height == 0 || b.width == 0 || b.height == 0 {
        return false;
    }
    a.intersects(b)
}

/// `LAYOUT-FITS` — every rect `layout::geometry` hands `render::draw` must
/// stay inside the frame it was computed for, and the panes it carves out of
/// the left column must never overlap each other or spill past the block
/// that borders them. Checked on every step (`check_all`, not a sampled
/// checker like `SYNC-IDEMPOTENT`) specifically so the fuzzer's
/// `Action::Resize` storm — which already drives the frame down to 1x1 and
/// up to 200x60 — exercises it at every size, including the degenerate ones
/// a user-draggable splitter newly makes reachable.
pub fn layout_fits(next: &Snapshot) -> Option<Violation> {
    let geo = &next.geometry;

    // The frame `geometry` was computed for is not itself a field of
    // `Geometry` — reconstruct it from the rects that partition it
    // exactly: `main` (post-messages-pane, post-find-panel) plus whatever
    // the messages pane, find panel, and footer splits carved off. Every
    // split partitions its input rect with no gap and no overlap, so the
    // union reconstructs the original frame exactly.
    let frame = geo
        .main
        .union(geo.footer)
        .union(geo.messages.unwrap_or_default())
        .union(geo.find_panel.map_or_default(|p| p.outer));

    let mut rects: Vec<(&str, Rect)> = vec![
        ("footer", geo.footer),
        ("explorer_inner", geo.explorer_inner),
        ("tabs_inner", geo.tabs_inner),
        ("center", geo.center),
        ("editor", geo.editor),
        ("main", geo.main),
    ];
    if let Some(r) = geo.messages {
        rects.push(("messages", r));
    }
    if let Some(r) = geo.left_block {
        rects.push(("left_block", r));
    }
    if let Some(r) = geo.tabs_divider {
        rects.push(("tabs_divider", r));
    }
    if let Some(r) = geo.title {
        rects.push(("title", r));
    }
    if let Some(r) = geo.find_panel.map(|p| p.outer) {
        rects.push(("find_panel", r));
    }
    if let Some(r) = geo.left_splitter {
        rects.push(("left_splitter", r));
    }

    for (name, rect) in &rects {
        if !within(*rect, frame) {
            return Some(Violation::new(
                "LAYOUT-FITS",
                format!("{name} {rect:?} does not lie inside the frame {frame:?}"),
            ));
        }
    }

    if let Some(left_block) = geo.left_block
        && overlaps(left_block, geo.center)
    {
        return Some(Violation::new(
            "LAYOUT-FITS",
            format!("left_block {left_block:?} overlaps center {:?}", geo.center),
        ));
    }

    // The three left-column sections, `tabs_divider` only when it exists
    // this frame. Named directly rather than indexed into a slice — there
    // are exactly three of them and every pair is checked explicitly, so no
    // indexing operation can ever be out of bounds.
    let mut column_rects: Vec<(&str, Rect)> = vec![
        ("explorer_inner", geo.explorer_inner),
        ("tabs_inner", geo.tabs_inner),
    ];
    if let Some(r) = geo.tabs_divider {
        column_rects.push(("tabs_divider", r));
    }
    for (i, (name_a, rect_a)) in column_rects.iter().enumerate() {
        for (name_b, rect_b) in column_rects.iter().skip(i + 1) {
            if overlaps(*rect_a, *rect_b) {
                return Some(Violation::new(
                    "LAYOUT-FITS",
                    format!(
                        "{name_a} {rect_a:?} overlaps {name_b} {rect_b:?} inside the left column"
                    ),
                ));
            }
        }
        if let Some(left_block) = geo.left_block
            && !within(*rect_a, left_block)
        {
            return Some(Violation::new(
                "LAYOUT-FITS",
                format!("{name_a} {rect_a:?} does not lie inside left_block {left_block:?}"),
            ));
        }
    }

    if geo.footer.intersects(geo.main) {
        return Some(Violation::new(
            "LAYOUT-FITS",
            format!("footer {:?} overlaps main {:?}", geo.footer, geo.main),
        ));
    }

    None
}

/// `LAYOUT-TILES` — the defect class `LAYOUT-FITS` above cannot see: a
/// frame column inside `main` that neither `left_block` nor `center` (each
/// including its own border columns — `geo.center`/`geo.left_block` are the
/// WHOLE block rect, not its inner content) ever paints. Containment and
/// overlap checks are blind to this by construction — nothing overlaps a
/// hole, it is simply missing — which is exactly how a wasted column
/// between the centre block's right border and the frame edge slipped
/// past every existing check. Checked on every step, same as `LAYOUT-FITS`,
/// so the fuzzer's `Action::Resize` storm exercises it at every width.
pub fn layout_tiles(next: &Snapshot) -> Option<Violation> {
    let geo = &next.geometry;
    let main = geo.main;
    if main.width == 0 {
        return None;
    }

    // `left_block` is `None` exactly when the left column isn't shown at
    // all — an empty, un-covering span rather than the zero rect (which
    // would wrongly read as covering column 0 of `main`).
    let left_span = geo.left_block.map(|b| (b.x, b.right()));
    let center_span = (geo.center.x, geo.center.right());

    for col in main.x..main.right() {
        let in_left = left_span.is_some_and(|(lo, hi)| col >= lo && col < hi);
        let in_center = col >= center_span.0 && col < center_span.1;
        if !in_left && !in_center {
            return Some(Violation::new(
                "LAYOUT-TILES",
                format!(
                    "frame column {col} inside main {main:?} is covered by neither \
                     left_block {:?} nor center {:?}",
                    geo.left_block, geo.center
                ),
            ));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `layout::geometry` always hands back the zero rect for a collapsed
    /// section, regardless of where the frame itself starts. Today the
    /// outer frame always starts at the origin too, which is exactly why the
    /// old plain corner comparison got away with treating the zero rect as
    /// contained — this pins the containment/overlap checks against a
    /// left column placed at a NON-zero origin, so the zero-rect placeholder
    /// is never mistaken for one that's merely out of bounds.
    #[test]
    fn collapsed_section_at_a_non_zero_origin_frame_reports_no_violation() {
        let frame = Rect::new(5, 3, 40, 20);
        let left_block = Rect::new(5, 3, 22, 20);
        let collapsed = Rect::new(0, 0, 0, 0);

        assert!(
            within(collapsed, frame),
            "a collapsed rect is nowhere, not out of bounds"
        );
        assert!(within(collapsed, left_block));
        assert!(
            !overlaps(collapsed, left_block),
            "a collapsed rect can never overlap a real one"
        );
        assert!(!overlaps(left_block, collapsed));
    }
}
