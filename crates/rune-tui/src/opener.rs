use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::Arc;

use rune_vfs::Vfs;

use crate::app::App;
use crate::exit_fallback::FILE_PREFIX;
use crate::messages::{self, Severity};
use crate::runtime::{Cmd, Effects, Msg};

// The shell outlives rune, so a failure is written where the next launch looks
// before rune hears of it; rune removes the file once it has shown the line.
// The link and the program travel as separate argv elements, never
// interpolated into the script, so a crafted link cannot inject a command.
const REAPER_SCRIPT: &str = r#"
"$1" "$2" </dev/null >/dev/null 2>&1
status=$?
if [ "$status" -ne 0 ] && [ -d "$3" ]; then
    tmp=$(mktemp "$3/.$4opener-XXXXXX") &&
        printf '%s exited with status %s for %s\n' "$1" "$status" "$2" > "$tmp" &&
        report="$3/${tmp##*/.}.txt" &&
        ln "$tmp" "$report" &&
        rm -f "$tmp" &&
        printf '%s' "$report"
fi
exit "$status"
"#;

pub fn open_cmd(url: String, report_dir: Option<PathBuf>) -> Cmd {
    Cmd::open_external(move || run_opener(opener(), &url, report_dir.as_deref()))
}

pub(crate) fn handle_failed(
    app: &mut App,
    text: String,
    report: Option<PathBuf>,
    effects: &mut Effects,
) {
    messages::warn(app, text);
    if let Some(report) = report {
        let vfs = Arc::clone(&app.vfs);
        effects.cmds.push(Cmd::open_external(move || {
            forget_report(vfs.as_ref(), &report).map(|text| Msg::Posted {
                severity: Severity::Warn,
                text,
            })
        }));
    }
}

pub(crate) fn forget_report(vfs: &dyn Vfs, report: &Path) -> Option<String> {
    vfs.remove(report).err().map(|e| {
        format!(
            "the opener report {} could not be removed, so the next launch shows it again: {e}",
            report.display()
        )
    })
}

#[cfg(target_os = "macos")]
fn opener() -> &'static str {
    "/usr/bin/open"
}

#[cfg(not(target_os = "macos"))]
fn opener() -> &'static str {
    "xdg-open"
}

fn run_opener(program: &str, url: &str, report_dir: Option<&Path>) -> Option<Msg> {
    let failed = |text: String, report: Option<PathBuf>| Some(Msg::OpenerFailed { text, report });
    match ProcessCommand::new("sh")
        .arg("-c")
        .arg(REAPER_SCRIPT)
        .arg("rune-opener")
        .arg(program)
        .arg(url)
        .arg(report_dir.unwrap_or(Path::new("")))
        .arg(FILE_PREFIX)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => None,
        Ok(output) => failed(
            format!("{program} exited with status {} for {url}", output.status),
            (!output.stdout.is_empty())
                .then(|| PathBuf::from(std::ffi::OsString::from_vec(output.stdout))),
        ),
        Err(e) => failed(format!("could not run {program} for {url}: {e}"), None),
    }
}

#[cfg(test)]
#[allow(clippy::panic, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::exit_fallback::ExitFallback;
    use rune_core::buffer::Buffer;
    use rune_vfs::{Disk, Mem};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct StateDir(PathBuf);

    impl StateDir {
        fn new() -> StateDir {
            let dir = std::env::temp_dir().join(format!(
                "rune-opener-{}-{}",
                std::process::id(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).expect("create the state dir");
            StateDir(dir)
        }
    }

    impl Drop for StateDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).expect("remove the state dir");
        }
    }

    fn app_on(dir: &StateDir) -> App {
        let disk: Arc<dyn Vfs + Send + Sync> = Arc::new(Disk);
        let mut app = App::new(Buffer::new(""), None, Arc::clone(&disk), None);
        app.exit_fallback = Some(ExitFallback::new(disk, dir.0.clone()));
        app
    }

    fn shown_by_next_launch(dir: &StateDir) -> Vec<String> {
        let mut app = app_on(dir);
        crate::exit_fallback::show_pending(&mut app);
        crate::messages::problems(&app)
            .into_iter()
            .map(String::from)
            .collect()
    }

    const URL: &str = "https://example.com";

    fn failed(msg: Option<Msg>) -> (String, Option<PathBuf>) {
        match msg {
            Some(Msg::OpenerFailed { text, report }) => (text, report),
            other => panic!("expected an opener failure, got {other:?}"),
        }
    }

    fn show_live(app: &mut App, msg: Option<Msg>) {
        let mut effects = Effects::default();
        let msg = msg.expect("a failing opener replies");
        crate::app::update(app, msg, &mut effects);
        for cmd in effects.cmds {
            assert!(cmd.run().is_none(), "the report is removed");
        }
    }

    fn is_the_failure(line: &str) -> bool {
        line.starts_with("last exit: false exited with status") && line.contains(URL)
    }

    #[test]
    fn an_opener_that_cannot_be_started_tells_the_user() {
        let (text, report) = failed(run_opener("rune-no-such-opener", URL, None));

        assert!(
            text.contains(URL) && text.contains("rune-no-such-opener"),
            "{text}"
        );
        assert_eq!(report, None);
    }

    #[test]
    fn an_opener_that_succeeds_posts_nothing_and_leaves_nothing() {
        let dir = StateDir::new();

        assert!(run_opener("true", URL, Some(&dir.0)).is_none());

        assert!(shown_by_next_launch(&dir).is_empty());
    }

    #[test]
    fn an_opener_failure_nobody_has_shown_yet_waits_for_the_next_launch() {
        let dir = StateDir::new();

        let (text, _) = failed(run_opener("false", URL, Some(&dir.0)));

        assert!(text.contains("exited with status"), "{text}");
        let lines = shown_by_next_launch(&dir);
        assert!(
            matches!(lines.as_slice(), [line] if is_the_failure(line)),
            "{lines:?}"
        );
    }

    #[test]
    fn an_opener_failure_shown_in_the_session_is_not_shown_again() {
        let dir = StateDir::new();
        let mut app = app_on(&dir);

        show_live(&mut app, run_opener("false", URL, Some(&dir.0)));

        let shown = crate::messages::problems(&app).join("\n");
        assert!(shown.contains("exited with status"), "{shown}");
        assert!(shown_by_next_launch(&dir).is_empty());
    }

    #[test]
    fn an_opener_failure_that_arrives_after_the_loop_closed_is_kept_for_the_next_launch() {
        let dir = StateDir::new();
        let (tx, rx) =
            crate::runtime::loop_channel(Some(ExitFallback::new(Arc::new(Disk), dir.0.clone())));
        assert!(rx.close().is_empty());

        let reply = run_opener("false", URL, Some(&dir.0)).expect("a failing opener replies");
        tx.send(reply);

        let lines = shown_by_next_launch(&dir);
        assert!(
            matches!(lines.as_slice(), [line] if is_the_failure(line)),
            "{lines:?}"
        );
    }

    #[test]
    fn a_report_that_cannot_be_removed_says_it_will_be_shown_again() {
        let text = forget_report(&Mem::new(), Path::new("/state/gone.txt"));

        assert!(text.is_some_and(|text| text.contains("shows it again")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_opens_links_with_xdg_open() {
        assert_eq!(opener(), "xdg-open");
    }
}
