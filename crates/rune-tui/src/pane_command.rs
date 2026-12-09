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
#[path = "pane_command_tests.rs"]
mod tests;
