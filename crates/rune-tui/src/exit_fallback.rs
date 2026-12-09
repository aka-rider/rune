use std::hash::{BuildHasher, Hasher, RandomState};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rune_vfs::Vfs;

use crate::app::App;
use crate::messages;

pub const FILE_PREFIX: &str = "exit-report-";
const FILE_SUFFIX: &str = ".txt";

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct ExitFallback {
    vfs: Arc<dyn Vfs + Send + Sync>,
    dir: PathBuf,
}

struct Pending {
    lines: Vec<String>,
    files: Vec<PathBuf>,
}

impl ExitFallback {
    pub fn new(vfs: Arc<dyn Vfs + Send + Sync>, dir: PathBuf) -> ExitFallback {
        ExitFallback { vfs, dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn keep(&self, lines: &[String]) -> io::Result<()> {
        self.vfs.mkdir_all(&self.dir)?;
        let name = format!(
            "{FILE_PREFIX}{}-{}-{:016x}{FILE_SUFFIX}",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed),
            RandomState::new().build_hasher().finish()
        );
        let target = self.dir.join(name);
        let temp = self
            .vfs
            .write_durable(&target, lines.join("\n").as_bytes())?;
        self.vfs.rename_excl(&temp, &target)
    }

    fn take_pending(&self) -> Vec<String> {
        let pending = match self.pending() {
            Ok(pending) => pending,
            Err(e) => return vec![format!("the last exit report could not be read: {e}")],
        };
        let mut texts: Vec<String> = pending
            .lines
            .iter()
            .map(|line| format!("last exit: {line}"))
            .collect();
        for file in &pending.files {
            if let Err(e) = self.vfs.remove(file) {
                texts.push(format!("the last exit report could not be cleared: {e}"));
            }
        }
        texts
    }

    fn pending(&self) -> io::Result<Pending> {
        let entries = match self.vfs.read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        let mut pending = Pending {
            lines: Vec::new(),
            files: Vec::new(),
        };
        for entry in entries
            .iter()
            .filter(|e| e.name.starts_with(FILE_PREFIX) && e.name.ends_with(FILE_SUFFIX))
        {
            let bytes = self.vfs.read(&entry.path)?;
            pending
                .lines
                .extend(String::from_utf8_lossy(&bytes).lines().map(String::from));
            pending.files.push(entry.path.clone());
        }
        Ok(pending)
    }
}

pub fn show_pending(app: &mut App) {
    let Some(fallback) = app.exit_fallback.as_ref() else {
        return;
    };
    for text in fallback.take_pending() {
        messages::error(app, text);
    }
}

pub fn keep_or_stderr(fallback: Option<&ExitFallback>, text: &str) -> io::Result<()> {
    match fallback.map(|fallback| fallback.keep(&[text.to_string()])) {
        Some(Ok(())) => Ok(()),
        Some(Err(why)) => crate::runtime::stderr_report(&format!(
            "{text} (it could not be kept for the next launch: {why})"
        )),
        None => crate::runtime::stderr_report(text),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use rune_core::buffer::Buffer;
    use rune_vfs::{Mem, VfsTestExt};

    use super::*;

    const STATE_DIR: &str = "/state";

    fn app_with_fallback(vfs: &Arc<Mem>) -> App {
        let shared: Arc<dyn Vfs + Send + Sync> = Arc::clone(vfs) as _;
        let mut app = App::new(Buffer::new(""), None, Arc::clone(&shared), None);
        app.exit_fallback = Some(ExitFallback::new(shared, PathBuf::from(STATE_DIR)));
        app
    }

    #[test]
    fn kept_lines_are_shown_by_the_next_launch_exactly_once() {
        let vfs = Arc::new(Mem::new());
        let mut app = app_with_fallback(&vfs);
        let fallback = app.exit_fallback.as_ref().expect("fallback");
        fallback
            .keep(&["first".to_string(), "second".to_string()])
            .expect("keep");
        fallback.keep(&["third".to_string()]).expect("keep again");

        show_pending(&mut app);
        let after_first = messages::posts(&app);
        show_pending(&mut app);

        assert_eq!(
            messages::problems(&app),
            ["last exit: first", "last exit: second", "last exit: third"]
        );
        assert_eq!(messages::posts(&app), after_first);
    }

    #[test]
    fn files_left_by_an_earlier_process_with_the_same_pid_do_not_block_keeping() {
        let vfs = Arc::new(Mem::new());
        let mut app = app_with_fallback(&vfs);
        for n in 0..1000 {
            let stale = format!(
                "{STATE_DIR}/{FILE_PREFIX}{}-{n}{FILE_SUFFIX}",
                std::process::id()
            );
            vfs.save_atomic(Path::new(&stale), b"")
                .expect("seed a stale report");
        }
        let fallback = app.exit_fallback.as_ref().expect("fallback");

        fallback.keep(&["fresh".to_string()]).expect("keep");

        show_pending(&mut app);
        assert_eq!(messages::problems(&app), ["last exit: fresh"]);
    }

    #[test]
    fn a_launch_without_a_state_directory_yet_shows_nothing() {
        let vfs = Arc::new(Mem::new());
        let mut app = app_with_fallback(&vfs);

        show_pending(&mut app);

        assert!(messages::problems(&app).is_empty());
    }
}
