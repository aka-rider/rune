use crate::app::App;
use crate::find::FilterKind;
use crate::focus::FocusChange;
use crate::keymap::GlobalCommand;
use crate::messages;
use crate::pane::Pane;
use crate::pane_bar_policy::{self, BarPolicy};
use crate::pane_global;
use crate::pane_quit::handle_quit_key;
use crate::pane_refusal::{registry_refusal, report_refusal};
use crate::runtime::Effects;
use crate::save;

pub(crate) fn handle_global_command(app: &mut App, cmd: GlobalCommand, effects: &mut Effects) {
    let left_painted_before = matches!(
        app.layout_mode(),
        crate::focus::LayoutMode::Split { .. } | crate::focus::LayoutMode::ExplorerOnly
    );

    // The blur is never an early return: a refused commit leaves focus on the
    // title, and quit, save, and close must stay reachable while an unusable
    // name is typed. The refusal is already posted by now, so `moves_focus`
    // alone decides which commands are skipped.
    let title_kept = app.blur_title(effects) == FocusChange::Refused;

    match pane_bar_policy::bar_policy(cmd) {
        BarPolicy::CloseBars => app.close_all_overlays(effects),
        BarPolicy::ToggleSearch => close_filesearch(app, effects),
        BarPolicy::LeaveOpen => {}
    }

    if title_kept && moves_focus(cmd) {
        return;
    }

    match cmd {
        GlobalCommand::ToggleLeft => {
            pane_global::toggle_left(app, left_painted_before, title_kept, effects);
        }
        GlobalCommand::FocusTitle => {
            run_if_available(app, cmd, effects, |app, _| app.focus_title());
        }
        GlobalCommand::FocusTabs => {
            if title_kept {
                pane_global::reveal_tabs(app);
            } else {
                pane_global::focus_tabs(app, effects);
            }
        }
        GlobalCommand::Save => run_if_available(app, cmd, effects, |app, effects| {
            let _ = save::trigger_save(
                app,
                app.active,
                save::SaveMode::Normal,
                save::SaveOrigin::Interactive,
                effects,
            );
        }),
        GlobalCommand::Help => pane_global::help(app, effects),
        GlobalCommand::QuitChord(key) => handle_quit_key(app, key, effects),
        // Closing the active document discards a refused name typed into its
        // title: `close_now` re-seeds the title from the document that takes over.
        // Focus then goes back to the editor, but only once the document is gone,
        // so a close that waits for a prompt keeps the refused name on the title.
        GlobalCommand::CloseFile => run_if_available(app, cmd, effects, |app, effects| {
            let closing = app.active;
            crate::workspace::request_close(app, closing, effects);
            if title_kept && app.doc(closing).is_none() {
                app.set_focus_pane(Pane::Editor, effects).ignore_refused();
            }
        }),
        GlobalCommand::NewDocument => pane_global::new_document(app, effects),
        GlobalCommand::TabSwitch(idx) => pane_global::tab_switch(app, idx, effects),
        GlobalCommand::ToggleReadOnly => {
            run_if_available(app, cmd, effects, |app, _| {
                crate::commands::reading::toggle(app)
            });
        }
        GlobalCommand::Merge => run_if_available(app, cmd, effects, crate::merge::toggle),
        GlobalCommand::ToggleMessages => messages::toggle(app, effects),
        GlobalCommand::Trash => pane_global::trash(app, effects),
        GlobalCommand::TogglePin => run_if_available(app, cmd, effects, |app, _| {
            crate::opentabs::limit::toggle_pin(app, app.active);
        }),
        GlobalCommand::ToggleSearch => crate::find::open(app, FilterKind::ThisFile, false, effects),
        GlobalCommand::SearchNext => search_step(app, true, effects),
        GlobalCommand::SearchPrev => search_step(app, false, effects),
        GlobalCommand::ToggleFileSearch => pane_global::toggle_file_search(app, effects),
        GlobalCommand::ToggleProjectSearch => {
            crate::find::open(app, FilterKind::Workspace, false, effects);
        }
        GlobalCommand::ToggleReplace => crate::find::open(app, FilterKind::ThisFile, true, effects),
        GlobalCommand::ToggleProjectReplace => {
            crate::find::open(app, FilterKind::Workspace, true, effects);
        }
        GlobalCommand::TogglePalette => pane_global::toggle_palette(app, effects),
        GlobalCommand::NavBack => crate::navhistory::back(app, effects),
        GlobalCommand::NavForward => crate::navhistory::forward(app, effects),
    }
}

// Commands that move the keyboard to another overlay or pane, switch the
// document, or flip its reading mode. While a refused title keeps the
// keyboard, running one would retry the blur and post the refusal again,
// or change the document, or re-seed the title, under the name being typed.
fn moves_focus(cmd: GlobalCommand) -> bool {
    match cmd {
        GlobalCommand::Help
        | GlobalCommand::NewDocument
        | GlobalCommand::TabSwitch(_)
        | GlobalCommand::ToggleMessages
        | GlobalCommand::ToggleSearch
        | GlobalCommand::SearchNext
        | GlobalCommand::SearchPrev
        | GlobalCommand::ToggleFileSearch
        | GlobalCommand::ToggleProjectSearch
        | GlobalCommand::ToggleReplace
        | GlobalCommand::ToggleProjectReplace
        | GlobalCommand::TogglePalette
        | GlobalCommand::NavBack
        | GlobalCommand::NavForward
        | GlobalCommand::ToggleReadOnly
        | GlobalCommand::FocusTitle => true,
        GlobalCommand::ToggleLeft
        | GlobalCommand::FocusTabs
        | GlobalCommand::Save
        | GlobalCommand::QuitChord(_)
        | GlobalCommand::CloseFile
        | GlobalCommand::Merge
        | GlobalCommand::Trash
        | GlobalCommand::TogglePin => false,
    }
}

fn run_if_available(
    app: &mut App,
    cmd: GlobalCommand,
    effects: &mut Effects,
    action: impl FnOnce(&mut App, &mut Effects),
) {
    if let Some(reason) = registry_refusal(app, crate::registry::CommandId::Global(cmd)) {
        report_refusal(app, reason);
    } else {
        action(app, effects);
    }
}

fn close_filesearch(app: &mut App, effects: &mut Effects) {
    if app.filesearch().is_some() {
        crate::filesearch::cancel(app, effects);
    }
}

fn search_step(app: &mut App, forward: bool, effects: &mut Effects) {
    if crate::find::project::active(app) {
        crate::find::project::step_hit(app, forward, effects);
    } else if app.find().is_some() {
        crate::find::follow::advance(app, forward);
    } else if !crate::find::follow::advance_closed(app, forward) {
        messages::warn(app, "no previous search");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::runtime::{CmdKind, Msg};
    use crate::workspace::close;
    use rune_core::buffer::Buffer;
    use rune_vfs::{Mem, Vfs, VfsTestExt};
    use std::path::Path;
    use std::sync::Arc;

    fn app() -> App {
        App::new(Buffer::new("hello"), None, Arc::new(Mem::new()), None)
    }

    fn fx() -> Effects {
        Effects::default()
    }

    #[test]
    fn an_invalid_title_refuses_the_palette_with_one_post() {
        let mut app = app();
        app.focus_title();
        app.title.set_text("bad/name");
        let posts_before = messages::posts(&app);

        let mut effects = Effects::default();
        handle_global_command(&mut app, GlobalCommand::TogglePalette, &mut effects);

        assert!(
            app.palette().is_none(),
            "a kept title must not open the palette"
        );
        assert_eq!(
            app.focus(),
            Pane::Title,
            "the invalid name keeps the keyboard"
        );
        assert_eq!(
            messages::posts(&app),
            posts_before + 1,
            "the refusal must post exactly once"
        );
    }

    #[test]
    fn f2_while_a_refused_name_is_typed_keeps_the_typed_name() {
        let mut app = app();
        app.focus_title();
        app.title.set_text("bad/name");

        let mut effects = Effects::default();
        handle_global_command(&mut app, GlobalCommand::FocusTitle, &mut effects);

        assert_eq!(app.title.text(), "bad/name");
    }

    #[test]
    fn close_file_on_a_refused_title_hands_focus_to_the_neighbour_editor() {
        let mem = Arc::new(Mem::new());
        mem.save_atomic(Path::new("/vault/first.md"), b"one")
            .unwrap();
        mem.save_atomic(Path::new("/vault/second.md"), b"two")
            .unwrap();
        let vfs: Arc<dyn Vfs + Send + Sync> = mem;
        let mut app = App::new(Buffer::new(""), None, vfs, None);
        let first = crate::workspace::open_path(&mut app, Path::new("/vault/first.md")).unwrap();
        crate::workspace::open_path(&mut app, Path::new("/vault/second.md")).unwrap();
        crate::workspace::switch_to(&mut app, first);
        let neighbour = close::neighbor_of(&app, first).unwrap();
        app.focus_title();
        app.title.set_text("bad/name");

        let mut effects = Effects::default();
        handle_global_command(&mut app, GlobalCommand::CloseFile, &mut effects);

        assert!(app.doc(first).is_none(), "CloseFile closes the document");
        assert_eq!(app.active, neighbour, "the neighbour takes over");
        assert_eq!(
            app.focus(),
            Pane::Editor,
            "the keyboard goes back to the editor"
        );
        assert_eq!(
            app.title.text(),
            crate::title::name_for(app.active_doc()),
            "the title shows the neighbour's name"
        );
    }

    #[test]
    fn toggle_left_shows_the_column_and_focuses_the_explorer() {
        let mut app = app();
        let mut effects = Effects::default();
        handle_global_command(&mut app, GlobalCommand::ToggleLeft, &mut effects);
        assert!(app.splits.left.is_shown());
        assert_eq!(app.focus(), Pane::Explorer);
    }

    #[test]
    fn toggle_left_hides_the_column_and_returns_focus_to_the_editor() {
        let mut app = app();
        let mut effects = Effects::default();
        handle_global_command(&mut app, GlobalCommand::ToggleLeft, &mut effects);
        handle_global_command(&mut app, GlobalCommand::ToggleLeft, &mut effects);
        assert!(!app.splits.left.is_shown());
        assert_eq!(app.focus(), Pane::Editor);
    }

    #[test]
    fn toggle_left_hide_branch_matches_a_direct_reconcile_call() {
        let mut via_command = app();
        let mut effects = Effects::default();
        via_command.splits.left.show();
        assert_eq!(
            via_command.set_focus_pane(Pane::Tabs, &mut effects),
            crate::focus::FocusChange::Moved
        );
        handle_global_command(&mut via_command, GlobalCommand::ToggleLeft, &mut effects);

        let mut via_reconcile = app();
        let mut effects = Effects::default();
        via_reconcile.splits.left.show();
        assert_eq!(
            via_reconcile.set_focus_pane(Pane::Tabs, &mut effects),
            crate::focus::FocusChange::Moved
        );
        via_reconcile.splits.left.hide();
        crate::focus::reconcile(&mut via_reconcile, &mut effects);

        assert_eq!(
            via_command.splits.left.is_shown(),
            via_reconcile.splits.left.is_shown()
        );
        assert_eq!(via_command.focus(), via_reconcile.focus());
        assert_eq!(via_command.focus(), Pane::Editor);
    }

    #[test]
    fn toggle_left_twice_is_identity() {
        let mut app = app();
        let before_shown = app.splits.left.is_shown();
        let before_focus = app.focus();
        let mut effects = Effects::default();
        handle_global_command(&mut app, GlobalCommand::ToggleLeft, &mut effects);
        handle_global_command(&mut app, GlobalCommand::ToggleLeft, &mut effects);
        assert_eq!(app.splits.left.is_shown(), before_shown);
        assert_eq!(app.focus(), before_focus);
    }

    #[test]
    fn toggle_left_on_a_too_small_frame_falls_back_to_the_editor() {
        let mut app = app();
        app.frame = Some(crate::app::FrameSize::new(5, 5));
        let mut effects = Effects::default();
        handle_global_command(&mut app, GlobalCommand::ToggleLeft, &mut effects);
        assert_eq!(app.focus(), Pane::Editor);
    }

    #[test]
    fn new_document_mints_activates_and_focuses_the_title() {
        let mut app = app();
        let n = app.documents.len();
        let before = app.active;
        let mut effects = Effects::default();

        handle_global_command(&mut app, GlobalCommand::NewDocument, &mut effects);

        assert_eq!(app.documents.len(), n + 1);
        assert_ne!(app.active, before);
        assert_eq!(app.active_doc().display_name.as_deref(), Some("Untitled 1"));
        assert_eq!(app.focus(), Pane::Title);
    }

    #[test]
    fn every_focus_moving_global_closes_an_open_find_panel() {
        for cmd in [
            GlobalCommand::ToggleLeft,
            GlobalCommand::FocusTitle,
            GlobalCommand::FocusTabs,
            GlobalCommand::ToggleMessages,
            GlobalCommand::Merge,
        ] {
            let mut app = app();
            crate::find::open(&mut app, FilterKind::ThisFile, false, &mut fx());
            assert!(app.find().is_some(), "test setup: panel is open");

            let mut effects = Effects::default();
            handle_global_command(&mut app, cmd, &mut effects);

            assert!(app.find().is_none(), "{cmd:?} must close the find panel");
        }
    }

    #[test]
    fn sup_o_chord_opens_filesearch_on_a_never_shown_left_column() {
        let mut app = app();
        app.frame = Some(crate::app::FrameSize::new(120, 34));
        assert!(!app.splits.left.is_shown(), "test setup: column hidden");
        let mut effects = Effects::default();

        crate::app::update(
            &mut app,
            Msg::Key(crate::keymap::KeyInput {
                code: crate::keymap::KeyCode::Char('o'),
                mods: crate::keymap::Mods {
                    shift: false,
                    alt: false,
                    ctrl: false,
                    sup: true,
                },
            }),
            &mut effects,
        );

        assert!(app.filesearch().is_some());
        assert_eq!(app.focus(), Pane::Explorer);
    }

    #[test]
    fn sup_o_chord_again_closes_and_restores_return_to() {
        let mut app = app();
        app.frame = Some(crate::app::FrameSize::new(120, 34));
        let second = app.open_document(rune_core::buffer::Buffer::new("second"));
        crate::workspace::switch_to(&mut app, second);
        let mut effects = Effects::default();
        let chord = crate::keymap::KeyInput {
            code: crate::keymap::KeyCode::Char('o'),
            mods: crate::keymap::Mods {
                shift: false,
                alt: false,
                ctrl: false,
                sup: true,
            },
        };

        crate::app::update(&mut app, Msg::Key(chord), &mut effects);
        assert!(app.filesearch().is_some(), "test setup: finder open");

        crate::app::update(&mut app, Msg::Key(chord), &mut effects);

        assert!(app.filesearch().is_none());
        assert_eq!(app.active, second);
        assert_eq!(app.focus(), Pane::Editor);
    }

    #[test]
    fn table_driven_close_gate_never_strands_filesearch_off_explorer() {
        use crate::keymap::GLOBAL_BINDINGS;

        for binding in GLOBAL_BINDINGS {
            let mut app = app();
            app.frame = Some(crate::app::FrameSize::new(120, 34));
            let active = app.active;
            crate::commands::edit::insert_char(&mut app, active, '!');
            let mut effects = Effects::default();
            crate::filesearch::open(&mut app, &mut effects);
            assert!(
                app.filesearch().is_some(),
                "test setup for {:?}",
                binding.cmd
            );

            handle_global_command(&mut app, binding.cmd, &mut effects);

            assert!(
                app.filesearch().is_none() || app.focus() == Pane::Explorer,
                "{:?} left the finder open with focus on {:?}",
                binding.cmd,
                app.focus()
            );
        }
    }

    #[test]
    fn trash_while_filesearch_is_open_closes_it_instead_of_trashing() {
        let mut app = app();
        let second = app.open_document(rune_core::buffer::Buffer::new("second"));
        crate::workspace::switch_to(&mut app, second);
        let mut effects = Effects::default();
        crate::filesearch::open(&mut app, &mut effects);

        handle_global_command(&mut app, GlobalCommand::Trash, &mut effects);

        assert!(app.filesearch().is_none());
        assert_eq!(app.active, second);
        assert_eq!(app.focus(), Pane::Editor);
        assert!(
            effects.cmds.iter().all(|c| c.kind() != CmdKind::Trash),
            "no trash Cmd must be spawned while the finder was open"
        );
        assert!(
            messages::newest_text(&app).is_some(),
            "a message was posted"
        );
    }

    #[test]
    fn toggle_left_while_filesearch_is_open_on_a_never_shown_column_lands_on_the_editor() {
        let mut app = app();
        app.frame = Some(crate::app::FrameSize::new(120, 34));
        assert!(
            !app.splits.left.is_shown(),
            "test setup: column never shown"
        );
        let mut effects = Effects::default();
        crate::filesearch::open(&mut app, &mut effects);
        assert!(app.filesearch().is_some(), "test setup: finder open");
        assert_eq!(
            app.focus(),
            Pane::Explorer,
            "test setup: finder's own override"
        );

        handle_global_command(&mut app, GlobalCommand::ToggleLeft, &mut effects);

        assert!(app.filesearch().is_none());
        assert_eq!(app.focus(), Pane::Editor);
        assert!(
            !app.splits.left.is_shown(),
            "the column must stay collapsed — its own Split was never really shown"
        );
    }

    #[test]
    fn toggle_search_refuses_to_open_during_an_active_merge() {
        let mut app = app();
        app.merge = crate::merge::MergeState::Active {
            doc: app.active,
            session: crate::merge::MergeSession {
                conflicts: Vec::new(),
                cur: 0,
                saved_display_name: None,
                theirs_obs: rune_db::ObsId::new(1).expect("nonzero"),
                theirs_text: String::new(),
                install_pos: 0,
            },
        };
        let mut effects = Effects::default();

        for cmd in [
            GlobalCommand::ToggleSearch,
            GlobalCommand::ToggleReplace,
            GlobalCommand::ToggleProjectReplace,
        ] {
            handle_global_command(&mut app, cmd, &mut effects);

            assert!(app.find().is_none(), "{cmd:?} must not open mid-merge");
            assert_eq!(
                messages::newest_text(&app),
                Some(crate::merge::hints::finish_first_refusal().as_str())
            );
        }
    }
}
