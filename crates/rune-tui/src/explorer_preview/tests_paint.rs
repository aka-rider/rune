#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ratatui::layout::Rect;
use rune_core::buffer::Buffer as CoreBuffer;
use rune_vfs::{Mem, Vfs, VfsTestExt};

use super::tests_common::{load_entries, run_cmds};
use super::*;
use crate::keymap::{KeyCode, KeyInput, Mods};
use crate::pointer::{MouseButton, MouseInput, MouseKind};
use crate::runtime::Msg;

const OPEN_BODY: &str = "the open document\nsecond line of it\n";
const PREVIEW_BODY: &str = "the previewed file\nand its second line\n";

fn long_body(tag: &str) -> String {
    (0..200).map(|n| format!("{tag} line {n}\n")).collect()
}

fn app_showing_preview(preview_body: &str, open_body: &str) -> (App, DocumentId) {
    let mem = Arc::new(Mem::new());
    mem.save_atomic(Path::new("/root/preview.md"), preview_body.as_bytes())
        .unwrap();
    let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(&mem) as Arc<dyn Vfs + Send + Sync>;
    let mut app = App::new(
        CoreBuffer::new(open_body),
        Some(
            crate::resolved::ResolvedPath::resolve(
                vfs.as_ref(),
                std::path::Path::new(&PathBuf::from("/root/open.md")),
            )
            .expect("the launch path resolves"),
        ),
        vfs,
        None,
    );
    app.splits.left.show();
    app.frame = Some(crate::app::FrameSize::new(80, 24));
    let open = app.active;
    let mut effects = Effects::default();
    assert_eq!(
        app.set_focus_pane(Pane::Explorer, &mut effects),
        crate::focus::FocusChange::Moved
    );
    load_entries(&mut app, &["preview.md"]);
    app.explorer.nav.move_by(1, app.explorer.entries.len());
    after_cursor_move(&mut app, &mut effects);
    run_cmds(&mut app, &mut effects);
    assert_eq!(
        shown_path(&app),
        Some(Path::new("/root/preview.md")),
        "test setup: the Explorer is previewing preview.md"
    );
    app.sync_view();
    (app, open)
}

fn mouse(app: &mut App, kind: MouseKind, dx: u16, dy: u16) {
    let editor = crate::layout::geometry(app.frame_area(), app).editor;
    let mut effects = Effects::default();
    crate::app::update(
        app,
        Msg::Mouse(MouseInput {
            kind,
            column: editor.x + dx,
            row: editor.y + dy,
            shift: false,
            alt: false,
            ctrl: false,
        }),
        &mut effects,
    );
}

struct Chrome {
    title: String,
    breadcrumb: String,
    footer: String,
}

fn chrome(app: &App) -> Chrome {
    let geo = crate::layout::geometry(app.frame_area(), app);
    let grid = crate::testgrid::grid(app, 80, 24);
    let title = geo.title.map(|rect| rect.y).expect("a title row");
    let breadcrumb = geo.center.y + geo.center.height - 1;
    Chrome {
        title: grid[title as usize].clone(),
        breadcrumb: grid[breadcrumb as usize].clone(),
        footer: grid[geo.footer.y as usize].clone(),
    }
}

#[test]
fn arrowing_onto_a_file_paints_it_while_the_active_document_stays_put() {
    let (app, open) = app_showing_preview(PREVIEW_BODY, OPEN_BODY);

    let grid = crate::testgrid::grid(&app, 80, 24);
    assert!(
        grid.iter().any(|row| row.contains("the previewed file")),
        "the previewed file's own text must reach the screen: {grid:#?}"
    );
    assert!(
        !grid.iter().any(|row| row.contains("the open document")),
        "the hidden active document must not be painted: {grid:#?}"
    );
    assert_eq!(
        app.active, open,
        "browsing never renames the active document"
    );
    assert_eq!(app.active_doc().buffer().content(), OPEN_BODY);
}

#[test]
fn scrolling_over_a_painted_preview_scrolls_the_preview_and_not_the_hidden_document() {
    let (mut app, open) = app_showing_preview(&long_body("preview"), &long_body("open"));
    let hidden_scroll_before = app.doc(open).unwrap().viewport.scroll_row;
    let hidden_caret_before = app.doc(open).unwrap().cursors().primary().position;
    let preview_scroll_before = app.shown_doc().viewport.scroll_row;

    mouse(&mut app, MouseKind::ScrollDown, 1, 1);
    app.sync_view();

    assert!(
        app.shown_doc().viewport.scroll_row > preview_scroll_before,
        "the wheel must move the document the user can see"
    );
    assert_eq!(
        app.doc(open).unwrap().viewport.scroll_row,
        hidden_scroll_before,
        "the hidden document's viewport must not move"
    );
    assert_eq!(
        app.doc(open).unwrap().cursors().primary().position,
        hidden_caret_before
    );
}

#[test]
fn clicking_a_painted_preview_opens_it_instead_of_moving_the_hidden_caret() {
    let (mut app, open) = app_showing_preview(PREVIEW_BODY, OPEN_BODY);
    let previewed = app.explorer.preview.as_ref().unwrap().id;
    let hidden_caret_before = app.doc(open).unwrap().cursors().primary().position;
    let hidden_scroll_before = app.doc(open).unwrap().viewport.scroll_row;

    mouse(&mut app, MouseKind::Down(MouseButton::Left), 4, 0);

    assert_eq!(
        app.active, previewed,
        "clicking what is on screen opens it rather than acting on a hidden document"
    );
    assert_eq!(
        app.doc(open).unwrap().cursors().primary().position,
        hidden_caret_before,
        "the previously active document's caret must be untouched"
    );
    assert_eq!(
        app.doc(open).unwrap().viewport.scroll_row,
        hidden_scroll_before
    );
    assert_eq!(
        app.active_doc().cursors().primary().position.get(),
        4,
        "the click lands on the document it was aimed at"
    );
}

#[test]
fn the_chrome_names_the_preview_and_withholds_the_caret_readout() {
    let (mut app, _open) = app_showing_preview(PREVIEW_BODY, OPEN_BODY);
    let mut effects = Effects::default();
    assert_eq!(
        app.set_focus_pane(Pane::Editor, &mut effects),
        crate::focus::FocusChange::Moved
    );
    crate::app::update(
        &mut app,
        Msg::Key(KeyInput {
            code: KeyCode::Char('x'),
            mods: Mods::NONE,
        }),
        &mut effects,
    );
    assert_eq!(
        app.set_focus_pane(Pane::Explorer, &mut effects),
        crate::focus::FocusChange::Moved
    );
    after_cursor_move(&mut app, &mut effects);
    run_cmds(&mut app, &mut effects);
    app.sync_view();
    assert!(
        app.active_doc().is_dirty(),
        "test setup: the hidden document has unsaved work"
    );
    assert!(
        app.explorer.preview.is_some(),
        "test setup: a preview is on screen"
    );

    let previewing = chrome(&app);
    assert!(
        previewing.title.contains("preview.md"),
        "the title names the file on screen: {:?}",
        previewing.title
    );
    assert!(
        !previewing.title.contains('\u{2022}'),
        "a preview cannot be dirty, so it carries no dirty marker: {:?}",
        previewing.title
    );
    assert!(
        previewing.breadcrumb.contains("preview.md"),
        "the breadcrumb names the previewed file: {:?}",
        previewing.breadcrumb
    );
    assert!(
        crate::footer::position_text(&app).is_none(),
        "a preview has no caret, so there is no Ln/Col to report"
    );
    assert!(
        !previewing.footer.contains("Ln "),
        "the footer withholds the readout while previewing: {:?}",
        previewing.footer
    );

    discard(&mut app);
    app.sync_view();

    let restored = chrome(&app);
    assert!(
        restored.title.contains("open.md"),
        "discarding returns the title to the active document: {:?}",
        restored.title
    );
    assert!(
        restored.title.contains('\u{2022}'),
        "and returns its dirty marker: {:?}",
        restored.title
    );
    assert!(
        restored.breadcrumb.contains("open.md"),
        "and returns the breadcrumb: {:?}",
        restored.breadcrumb
    );
    assert!(
        crate::footer::position_text(&app).is_some(),
        "and returns the caret readout"
    );
    assert!(restored.footer.contains("Ln "), "{:?}", restored.footer);
}

fn tabs_pane(app: &App) -> Rect {
    crate::layout::geometry(app.frame_area(), app).tabs_inner
}

/// Opens named documents until the tab list holds `total` tabs.
fn open_tabs_until(app: &mut App, total: usize) {
    for n in 0..total - app.documents.order().len() {
        let id = app.open_document(CoreBuffer::new("body"));
        app.doc_mut(id).unwrap().display_name = Some(format!("tab-{n}.md"));
    }
    app.sync_view();
}

/// Opens enough documents that the tab list is longer than the Tabs pane.
fn overfill_tabs(app: &mut App) -> Rect {
    let rows = usize::from(tabs_pane(app).height);
    assert!(rows >= 2, "test setup: the Tabs pane has room for rows");
    open_tabs_until(app, rows + 3);
    tabs_pane(app)
}

fn pane_rows(app: &App, pane: Rect) -> Vec<String> {
    let grid = crate::testgrid::grid(app, app.frame_width(), app.frame_height());
    (pane.y..pane.y + pane.height)
        .map(|y| grid[y as usize].clone())
        .collect()
}

#[test]
fn a_tab_list_that_fills_the_pane_still_lists_the_preview_on_the_last_row() {
    let (mut app, _open) = app_showing_preview(PREVIEW_BODY, OPEN_BODY);
    let pane = overfill_tabs(&mut app);

    let rows = pane_rows(&app, pane);

    assert!(
        rows.last().unwrap().contains("preview.md"),
        "the preview takes the pane's last row: {rows:#?}"
    );
    assert_eq!(
        rows.iter().filter(|row| row.contains("preview.md")).count(),
        1,
        "and appears once: {rows:#?}"
    );
    assert!(
        rows[..rows.len() - 1].iter().all(|row| row.contains(".md")),
        "every other row is still a tab: {rows:#?}"
    );
}

#[test]
fn arrowing_to_the_last_tab_keeps_it_painted_above_the_preview_row() {
    let (mut app, _open) = app_showing_preview(PREVIEW_BODY, OPEN_BODY);
    let pane = overfill_tabs(&mut app);
    let mut effects = Effects::default();
    assert_eq!(
        app.set_focus_pane(Pane::Tabs, &mut effects),
        crate::focus::FocusChange::Moved
    );
    let last = app.documents.order().len() - 1;

    for _ in 0..=last {
        let outcome = crate::opentabs::handle_key(
            &mut app,
            KeyInput {
                code: KeyCode::Down,
                mods: Mods::NONE,
            },
            &mut effects,
        );
        assert_eq!(outcome, crate::keymap::KeyOutcome::Consumed);
    }

    assert_eq!(app.tabs.nav.cursor, last);
    let rows = pane_rows(&app, pane);
    let tail = &rows[rows.len() - 2..];
    assert!(
        tail[0].contains(&format!("tab-{}.md", last - 1)),
        "the cursor tab is the last tab row: {rows:#?}"
    );
    assert!(
        tail[0].contains('\u{203a}'),
        "the cursor marks it: {rows:#?}"
    );
    assert!(tail[1].contains("preview.md"), "{rows:#?}");
}

#[test]
fn clicking_the_preview_row_of_a_full_tab_list_opens_the_preview() {
    let (mut app, _open) = app_showing_preview(PREVIEW_BODY, OPEN_BODY);
    app.frame = Some(crate::app::FrameSize::new(80, 14));
    let pane = tabs_pane(&app);
    assert!(
        pane.height < 10,
        "test setup: a full pane stays within the tab limit"
    );
    open_tabs_until(&mut app, usize::from(pane.height));
    let previewed = app.explorer.preview.as_ref().unwrap().id;
    let mut effects = Effects::default();

    crate::app::update(
        &mut app,
        Msg::Mouse(MouseInput {
            kind: MouseKind::Down(MouseButton::Left),
            column: pane.x + 1,
            row: pane.y + pane.height - 1,
            shift: false,
            alt: false,
            ctrl: false,
        }),
        &mut effects,
    );

    assert_eq!(app.active, previewed);
}

#[test]
fn a_preview_appearing_over_a_cursor_on_the_last_tab_row_keeps_that_tab_painted() {
    let (mut app, _open) = app_showing_preview(PREVIEW_BODY, OPEN_BODY);
    let pane = overfill_tabs(&mut app);
    discard(&mut app);
    let bottom = usize::from(pane.height) - 1;
    app.tabs.nav.cursor = bottom;
    assert_eq!(app.tabs.nav.top, 0, "test setup: the window is unscrolled");

    let mut effects = Effects::default();
    install(&mut app, Document::new(CoreBuffer::new("x")), &mut effects);

    let rows = pane_rows(&app, pane);
    let cursor_tab = format!("tab-{}.md", bottom - 1);
    assert!(
        rows.iter().any(|row| row.contains(&cursor_tab)),
        "the cursor tab stays on screen beside the new preview row: {rows:#?}"
    );
}

#[test]
fn the_title_marks_a_previewed_file_as_a_preview_until_it_is_discarded() {
    let (mut app, _open) = app_showing_preview(PREVIEW_BODY, OPEN_BODY);

    let previewing = chrome(&app);
    assert!(
        previewing.title.contains("preview.md (preview)"),
        "the title says this is a preview, not an open tab: {:?}",
        previewing.title
    );

    discard(&mut app);
    app.sync_view();

    let restored = chrome(&app);
    assert!(
        !restored.title.contains("(preview)"),
        "the open document carries no preview mark: {:?}",
        restored.title
    );
}
