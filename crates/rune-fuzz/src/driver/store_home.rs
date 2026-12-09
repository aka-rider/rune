use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_HOME: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreOpen {
    Healthy,
    Blocked,
}

pub(super) struct StoreHome {
    dir: PathBuf,
    db_opened: bool,
}

impl StoreHome {
    pub(super) fn create() -> io::Result<StoreHome> {
        let dir = std::env::temp_dir().join(format!(
            "rune-fuzz-store-{}-{}",
            std::process::id(),
            NEXT_HOME.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(StoreHome {
            dir,
            db_opened: false,
        })
    }

    pub(super) fn db_path(&self) -> PathBuf {
        self.dir
            .join(rune_db::db_file_name(rune_db::SCHEMA_VERSION))
    }

    pub(super) fn has_opened_db_file(&self) -> bool {
        self.db_opened
    }

    pub(super) fn record_open(&mut self, open: StoreOpen) {
        self.db_opened |= open == StoreOpen::Healthy;
    }

    pub(super) fn open_path(&self, open: StoreOpen) -> io::Result<PathBuf> {
        match open {
            StoreOpen::Healthy => Ok(self.db_path()),
            StoreOpen::Blocked => {
                let blocker = self.dir.join("blocker");
                std::fs::write(&blocker, b"not a directory")?;
                Ok(blocker.join(rune_db::db_file_name(rune_db::SCHEMA_VERSION)))
            }
        }
    }
}

impl Drop for StoreHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
