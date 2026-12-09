use ratatui::text::Span;

use crate::app::App;
use crate::diff_view::keys::{DiffCommand, label_for as verb_key};
use crate::footer_hints::hint_entry_spans;
use crate::guard::{self, GuardKind, GuardPrompt};
use crate::keymap::GlobalCommand;

pub(crate) fn hint_row<const N: usize>(
    app: &App,
    entries: [(String, &'static str); N],
) -> Vec<Span<'static>> {
    entries
        .into_iter()
        .enumerate()
        .flat_map(|(i, (key, help))| hint_entry_spans(&app.theme, i, key, help, true))
        .collect()
}

pub(crate) fn disk_changed_spans(app: &App) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(
        "\u{21c4} disk changed",
        app.theme.chrome.footer_hint,
    )];
    if let Some((label, help)) = crate::global::hint_for(GlobalCommand::Merge) {
        spans.extend(hint_entry_spans(&app.theme, 1, label, help, true));
    }
    spans
}

pub(crate) fn merge_hint_spans(app: &App, unresolved: usize) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(
        "\u{2699} merge \u{2014} ",
        app.theme.chrome.footer_hint,
    )];
    spans.extend(hint_row(
        app,
        [
            (verb_key(DiffCommand::TakeTheirs), "take disk"),
            (verb_key(DiffCommand::TakeOurs), "keep yours"),
            (verb_key(DiffCommand::NextHunk), "next"),
            (verb_key(DiffCommand::PrevHunk), "prev"),
        ],
    ));
    spans.push(Span::styled(
        format!("  · {unresolved} left"),
        app.theme.chrome.footer_hint,
    ));
    spans
}

/// A Guard's prompt text plus its answer hints, built from the SAME
/// `guard::GuardOption` consts `handle_guard_key` dispatches on, so this
/// render can never drift from what those keys actually do.
pub(crate) fn guard_spans(app: &App, prompt: &GuardPrompt) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let discarding_untitled_draft = matches!(prompt.kind, GuardKind::DirtyClose)
        && app.doc(prompt.doc).is_some_and(|doc| doc.path().is_none());

    // Deliberately not `title::name_for`: for a pathless draft that answers
    // with the editable `.md` stub, and a prompt reading "unsaved changes
    // in .md" would name nothing at all.
    let options: &[guard::GuardOption] = match &prompt.kind {
        GuardKind::DirtyClose | GuardKind::DirtyQuit => {
            let name = app
                .doc(prompt.doc)
                .map_or_default(|doc| doc.file_name().to_string());
            spans.push(Span::styled(
                format!("unsaved changes in {name} \u{2014} "),
                app.theme.chrome.footer_hint,
            ));
            guard::DIRTY_CLOSE_OPTIONS
        }
        GuardKind::RenameCollision { target } => {
            spans.push(Span::styled(
                format!("{target} already exists  "),
                app.theme.chrome.footer_hint,
            ));
            // Without a durable store there is nowhere to preserve
            // the replaced file's bytes, so the option is not offered at
            // all — an offer the app would then refuse is worse than none.
            if crate::rename::replace_allowed(app) {
                guard::RENAME_COLLISION_OPTIONS
            } else {
                &[]
            }
        }
        GuardKind::DiskConflict => {
            let name = app
                .doc(prompt.doc)
                .map_or_default(|doc| doc.file_name().to_string());
            spans.push(Span::styled(
                format!("{name} changed on disk \u{2014} "),
                app.theme.chrome.footer_hint,
            ));
            if crate::merge::recovery_for(app, prompt.doc).is_some() {
                guard::DISK_CONFLICT_OPTIONS
            } else {
                guard::DISK_CONFLICT_STORELESS_OPTIONS
            }
        }
        GuardKind::Trash { path, subject } => {
            let name = crate::trash::display_name(path);
            let what = match subject {
                guard::TrashSubject::File => "",
                guard::TrashSubject::Symlink => "symlink ",
            };
            spans.push(Span::styled(
                format!("Trash {what}{name}? "),
                app.theme.chrome.footer_hint,
            ));
            guard::TRASH_OPTIONS
        }
    };

    for (i, opt) in options.iter().chain([&guard::GUARD_CANCEL]).enumerate() {
        let help = if discarding_untitled_draft && opt.key == guard::DIRTY_CLOSE_DISCARD.key {
            "discard for good"
        } else {
            opt.help
        };
        spans.extend(hint_entry_spans(&app.theme, i, opt.key.label(), help, true));
    }
    spans
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use crate::app::App;
    use crate::diff_view::keys::{DiffCommand, label_for as verb_key};
    use crate::footer::footer_text;
    use rune_core::buffer::Buffer;
    use rune_vfs::Mem;
    use std::sync::Arc;

    fn app_with(content: &str) -> App {
        App::new(Buffer::new(content), None, Arc::new(Mem::new()), None)
    }

    fn app_with_path(content: &str) -> App {
        let vfs = Arc::new(Mem::new());
        let launch =
            crate::resolved::ResolvedPath::resolve(vfs.as_ref(), std::path::Path::new("/doc.md"))
                .expect("the launch path resolves");
        App::new(Buffer::new(content), Some(launch), vfs, None)
    }

    #[test]
    fn merge_hint_names_one_key_per_action() {
        let mut app = app_with("hello");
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

        let [theirs, ours, next, prev] = [
            DiffCommand::TakeTheirs,
            DiffCommand::TakeOurs,
            DiffCommand::NextHunk,
            DiffCommand::PrevHunk,
        ]
        .map(verb_key);
        assert_eq!(
            footer_text(&app),
            format!(
                "\u{2699} merge \u{2014} {theirs} take disk  {ours} keep yours  {next} next  {prev} prev  · 0 left"
            )
        );
    }

    #[test]
    fn guard_mode_offers_every_answer_as_a_plain_key_hint() {
        let mut app = app_with_path("hello");
        let doc = app.active;
        app.guard = Some(crate::guard::GuardPrompt {
            doc,
            kind: crate::guard::GuardKind::DirtyClose,
        });

        let text = footer_text(&app);
        for opt in crate::guard::DIRTY_CLOSE_OPTIONS
            .iter()
            .chain([&crate::guard::GUARD_CANCEL])
        {
            let hint = format!("{} {}", opt.key.label(), opt.help);
            assert!(
                text.contains(&hint),
                "expected {hint:?} in the Guard footer text {text:?}"
            );
        }
        assert!(
            text.ends_with("S save  D discard  \u{238b} cancel"),
            "key hints carry no brackets: {text:?}"
        );
    }

    #[test]
    fn guard_mode_on_an_untitled_draft_warns_the_discard_is_permanent() {
        let mut app = app_with("hello");
        let doc = app.active;
        app.guard = Some(crate::guard::GuardPrompt {
            doc,
            kind: crate::guard::GuardKind::DirtyClose,
        });

        let text = footer_text(&app);
        assert!(
            text.ends_with("S save  D discard for good  \u{238b} cancel"),
            "an untitled draft's discard must warn it forgets the recovery record too: {text:?}"
        );
    }

    #[test]
    fn guard_mode_dirty_quit_on_an_untitled_draft_keeps_the_plain_wording() {
        let mut app = app_with("hello");
        let doc = app.active;
        app.guard = Some(crate::guard::GuardPrompt {
            doc,
            kind: crate::guard::GuardKind::DirtyQuit,
        });

        let text = footer_text(&app);
        assert!(
            text.ends_with("S save  D discard  \u{238b} cancel"),
            "quitting discards every dirty document at once, not just the one shown: {text:?}"
        );
    }
}
