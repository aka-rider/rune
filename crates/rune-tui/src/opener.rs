use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};

use crate::exit_fallback::FILE_PREFIX;
use crate::runtime::{Cmd, Msg};

// The opener runs under a shell that outlives rune: when the opener fails
// after rune is gone, the shell is the only process left to say so, and it
// leaves the line where the next launch looks. `url` and the program travel
// as separate argv elements, never interpolated into the script, so a crafted
// link can never inject a command. The scheme allowlist that gates what
// reaches here at all lives in `rune_nav::resolve`, the only producer of
// `Destination::Url`.
const REAPER_SCRIPT: &str = r#"
"$1" "$2"
status=$?
if [ "$status" -ne 0 ] && [ -d "$3" ] && ! kill -0 "$4" 2>/dev/null; then
    printf '%s exited with status %s for %s\n' "$1" "$status" "$2" >> "$3/$5opener-$$.txt"
fi
exit "$status"
"#;

pub fn open_cmd(url: String, report_dir: Option<PathBuf>) -> Cmd {
    let owner = std::process::id();
    Cmd::open_external(move || run_opener(opener(), &url, report_dir.as_deref(), owner))
}

#[cfg(target_os = "macos")]
fn opener() -> &'static str {
    "/usr/bin/open"
}

#[cfg(not(target_os = "macos"))]
fn opener() -> &'static str {
    "xdg-open"
}

fn run_opener(program: &str, url: &str, report_dir: Option<&Path>, owner: u32) -> Option<Msg> {
    let warn = |text: String| {
        Some(Msg::Posted {
            severity: crate::messages::Severity::Warn,
            text,
        })
    };
    match ProcessCommand::new("sh")
        .arg("-c")
        .arg(REAPER_SCRIPT)
        .arg("rune-opener")
        .arg(program)
        .arg(url)
        .arg(report_dir.unwrap_or(Path::new("")))
        .arg(owner.to_string())
        .arg(FILE_PREFIX)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => None,
        Ok(status) => warn(format!("{program} exited with status {status} for {url}")),
        Err(e) => warn(format!("could not run {program} for {url}: {e}")),
    }
}

#[cfg(test)]
#[allow(clippy::panic, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::exit_fallback::ExitFallback;
    use crate::messages::Severity;
    use rune_core::buffer::Buffer;
    use rune_vfs::{Disk, Mem};
    use std::path::PathBuf;
    use std::sync::Arc;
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

    fn shown_by_next_launch(dir: &StateDir) -> Vec<String> {
        let mut app = App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);
        app.exit_fallback = Some(ExitFallback::new(Arc::new(Disk), dir.0.clone()));
        crate::exit_fallback::show_pending(&mut app);
        crate::messages::problems(&app)
            .into_iter()
            .map(String::from)
            .collect()
    }

    const URL: &str = "https://example.com";

    fn posted(msg: Option<Msg>) -> (Severity, String) {
        match msg {
            Some(Msg::Posted { severity, text }) => (severity, text),
            other => panic!("expected a posted warning, got {other:?}"),
        }
    }

    fn live_owner() -> u32 {
        std::process::id()
    }

    fn dead_owner() -> u32 {
        let mut child = ProcessCommand::new("true").spawn().expect("spawn true");
        child.wait().expect("wait for true");
        child.id()
    }

    #[test]
    fn an_opener_that_cannot_be_started_tells_the_user() {
        let (severity, text) = posted(run_opener("rune-no-such-opener", URL, None, live_owner()));

        assert_eq!(severity, Severity::Warn);
        assert!(
            text.contains(URL) && text.contains("rune-no-such-opener"),
            "{text}"
        );
    }

    #[test]
    fn an_opener_that_fails_tells_the_user() {
        let (severity, text) = posted(run_opener("false", URL, None, live_owner()));

        assert_eq!(severity, Severity::Warn);
        assert!(text.contains("exited with status"), "{text}");
    }

    #[test]
    fn an_opener_that_succeeds_posts_nothing() {
        assert!(run_opener("true", URL, None, live_owner()).is_none());
    }

    #[test]
    fn an_opener_that_fails_after_rune_quit_leaves_its_report_for_the_next_launch() {
        let dir = StateDir::new();

        run_opener("false", URL, Some(&dir.0), dead_owner());

        let lines = shown_by_next_launch(&dir);
        assert!(
            matches!(lines.as_slice(), [line]
                if line.starts_with("last exit: false exited with status") && line.contains(URL)),
            "{lines:?}"
        );
    }

    #[test]
    fn an_opener_that_fails_while_rune_runs_is_reported_in_the_session_only() {
        let dir = StateDir::new();

        let (_, text) = posted(run_opener("false", URL, Some(&dir.0), live_owner()));

        assert!(text.contains("exited with status"), "{text}");
        assert!(shown_by_next_launch(&dir).is_empty());
    }

    #[test]
    fn an_opener_that_succeeds_after_rune_quit_leaves_nothing() {
        let dir = StateDir::new();

        assert!(run_opener("true", URL, Some(&dir.0), dead_owner()).is_none());

        assert!(shown_by_next_launch(&dir).is_empty());
    }

    #[test]
    fn an_opener_failure_that_arrives_after_the_loop_closed_is_kept_for_the_next_launch() {
        let dir = StateDir::new();
        let fallback = ExitFallback::new(Arc::new(Disk), dir.0.clone());
        let (tx, rx) = crate::runtime::loop_channel(Some(fallback));
        assert!(rx.close().is_empty());
        let warning = run_opener("false", URL, None, live_owner());

        tx.send(warning.expect("a failing opener warns"));

        let lines = shown_by_next_launch(&dir);
        assert!(
            matches!(lines.as_slice(), [line]
                if line.starts_with("last exit: false exited with status") && line.contains(URL)),
            "{lines:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_opens_links_with_xdg_open() {
        assert_eq!(opener(), "xdg-open");
    }
}
