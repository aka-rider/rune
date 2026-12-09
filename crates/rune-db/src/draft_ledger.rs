use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rune_vfs::Vfs;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::ids::{DocId, SessionId};
use crate::observation::hash_bytes;
use crate::scratch::{OnDisk, Published, PublishedRow};

pub(crate) const LEDGER_SUFFIX: &str = "-draft-ledger";
pub(crate) const LOCK_SUFFIX: &str = "-draft-ledger.lock";
pub(crate) const REWRITE_SUFFIX: &str = "-draft-ledger.rewrite";
pub(crate) const BLOBS_SUFFIX: &str = "-draft-ledger.blobs";
const PART_SUFFIX: &str = ".part";
const LEDGER_MODE: u32 = 0o600;
const NEWLINE: u8 = b'\n';

#[derive(Clone, Debug)]
pub(crate) struct DraftLedger {
    path: PathBuf,
    lock: PathBuf,
    rewrite: PathBuf,
    blobs: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedDraft {
    pub row: DocId,
    pub path: PathBuf,
    pub since: SincePublish,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SincePublish {
    Unchanged,
    Changed { published: Option<Vec<u8>> },
}

#[derive(Default)]
pub(crate) struct Settlement {
    pub(crate) notices: Vec<String>,
    pub(crate) named_drafts: Vec<NamedDraft>,
}

#[derive(Debug)]
pub struct DraftLedgerEntry {
    ledger: DraftLedger,
    line: Vec<u8>,
    hash: String,
    published: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    row: i64,
    path: String,
    hash: String,
}

enum Verdict {
    Settled,
    Deferred,
    Handover { file_changed: bool },
    Failed(String),
}

impl DraftLedgerEntry {
    pub fn record(self) -> Result<(), Error> {
        let ledger = &self.ledger;
        let _lock = ledger.lock()?;
        ledger.keep_copy(&self.hash, &self.published)?;
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .mode(LEDGER_MODE)
            .open(&ledger.path)?;
        if ends_mid_line(&file)? {
            file.write_all(&[NEWLINE])?;
        }
        file.write_all(&self.line)?;
        file.sync_all()?;
        ledger.sync_dir()
    }
}

impl DraftLedger {
    pub(crate) fn beside(db_path: &Path) -> DraftLedger {
        DraftLedger {
            path: crate::versioning::sidecar_path(db_path, LEDGER_SUFFIX),
            lock: crate::versioning::sidecar_path(db_path, LOCK_SUFFIX),
            rewrite: crate::versioning::sidecar_path(db_path, REWRITE_SUFFIX),
            blobs: crate::versioning::sidecar_path(db_path, BLOBS_SUFFIX),
        }
    }

    pub(crate) fn entry(
        &self,
        row: DocId,
        named: &Path,
        published: &[u8],
    ) -> Result<DraftLedgerEntry, Error> {
        let entry = Entry {
            row: row.0,
            path: crate::paths::to_db_string(named)?,
            hash: hash_bytes(published),
        };
        let mut line = serde_json::to_vec(&entry)
            .map_err(|e| Error::Invalid(format!("draft ledger entry: {e}")))?;
        line.push(NEWLINE);
        Ok(DraftLedgerEntry {
            ledger: self.clone(),
            line,
            hash: entry.hash,
            published: published.to_vec(),
        })
    }

    fn lock(&self) -> Result<File, Error> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(LEDGER_MODE)
            .open(&self.lock)?;
        lock_exclusive(&file)?;
        Ok(file)
    }

    fn sync_dir(&self) -> Result<(), Error> {
        if let Some(dir) = self.path.parent() {
            File::open(dir)?.sync_all()?;
        }
        Ok(())
    }

    fn rewrite_with(&self, kept: &[&[u8]]) -> Result<(), Error> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(LEDGER_MODE)
            .open(&self.rewrite)?;
        for line in kept {
            file.write_all(line)?;
            file.write_all(&[NEWLINE])?;
        }
        file.sync_all()?;
        std::fs::rename(&self.rewrite, &self.path)?;
        self.sync_dir()
    }

    pub(crate) fn settle(
        &self,
        conn: &mut Connection,
        fs: &dyn Vfs,
        liveness_check: &dyn Fn(i64, &str) -> bool,
        own_session: SessionId,
    ) -> Settlement {
        let mut settlement = Settlement::default();
        if let Err(e) = self.settle_into(conn, fs, liveness_check, own_session, &mut settlement) {
            settlement.notices.push(format!(
                "draft ledger at {} could not be settled: {e}",
                self.path.display()
            ));
        }
        settlement
    }

    fn settle_into(
        &self,
        conn: &mut Connection,
        fs: &dyn Vfs,
        liveness_check: &dyn Fn(i64, &str) -> bool,
        own_session: SessionId,
        settlement: &mut Settlement,
    ) -> Result<(), Error> {
        let _lock = self.lock()?;
        let raw = match std::fs::read(&self.path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if raw.is_empty() {
            return Ok(());
        }
        let cut = raw
            .iter()
            .rposition(|b| *b == NEWLINE)
            .map_or(0, |end| end + 1);
        let (complete, torn) = raw.split_at_checked(cut).unwrap_or((&[], &raw));
        if !torn.is_empty() {
            settlement.notices.push(UNFINISHED_ENTRY_NOTICE.to_string());
        }
        let mut kept = Vec::new();
        let mut kept_hashes = Vec::new();
        for line in complete.split(|b| *b == NEWLINE).filter(|l| !l.is_empty()) {
            let Ok(entry) = serde_json::from_slice::<Entry>(line) else {
                settlement.notices.push(UNREADABLE_ENTRY_NOTICE.to_string());
                continue;
            };
            match judge(&entry, conn, fs, liveness_check, own_session) {
                Verdict::Settled => {}
                Verdict::Deferred => {
                    kept_hashes.push(entry.hash);
                    kept.push(line);
                }
                Verdict::Handover { file_changed } => {
                    let since = if file_changed {
                        SincePublish::Changed {
                            published: self.published_copy(&entry, &mut settlement.notices),
                        }
                    } else {
                        SincePublish::Unchanged
                    };
                    settlement.named_drafts.push(NamedDraft {
                        row: DocId(entry.row),
                        path: PathBuf::from(&entry.path),
                        since,
                    });
                    kept_hashes.push(entry.hash);
                    kept.push(line);
                }
                Verdict::Failed(reason) => {
                    settlement.notices.push(format!(
                        "a named draft may reappear as an Untitled draft: {reason}"
                    ));
                    kept_hashes.push(entry.hash);
                    kept.push(line);
                }
            }
        }
        self.rewrite_with(&kept)?;
        self.sweep_copies(&kept_hashes, &mut settlement.notices);
        Ok(())
    }

    fn keep_copy(&self, hash: &str, published: &[u8]) -> Result<(), Error> {
        std::fs::create_dir_all(&self.blobs)?;
        self.sync_dir()?;
        let copy = self.blobs.join(hash);
        let mut part = copy.clone().into_os_string();
        part.push(PART_SUFFIX);
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(LEDGER_MODE)
            .open(&part)?;
        file.write_all(published)?;
        file.sync_all()?;
        std::fs::rename(&part, &copy)?;
        File::open(&self.blobs)?.sync_all()?;
        Ok(())
    }

    fn published_copy(&self, entry: &Entry, notices: &mut Vec<String>) -> Option<Vec<u8>> {
        let problem = match std::fs::read(self.blobs.join(&entry.hash)) {
            Ok(bytes) if hash_bytes(&bytes) == entry.hash => return Some(bytes),
            Ok(_) => "is damaged".to_string(),
            Err(e) if e.kind() == ErrorKind::NotFound => "is missing".to_string(),
            Err(e) => format!("could not be read ({e})"),
        };
        notices.push(format!(
            "the copy rune saved to {} {problem}, so its draft opens as unsaved changes without a merge",
            entry.path
        ));
        None
    }

    fn sweep_copies(&self, kept_hashes: &[String], notices: &mut Vec<String>) {
        let entries = match std::fs::read_dir(&self.blobs) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return,
            Err(e) => {
                notices.push(format!(
                    "draft ledger: saved copies at {} could not be listed: {e}",
                    self.blobs.display()
                ));
                return;
            }
        };
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(e) => {
                    notices.push(format!(
                        "draft ledger: a saved copy could not be listed: {e}"
                    ));
                    continue;
                }
            };
            let kept = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| kept_hashes.iter().any(|hash| hash == name));
            if kept {
                continue;
            }
            if let Err(e) = std::fs::remove_file(&path) {
                notices.push(format!(
                    "draft ledger: a settled copy at {} could not be deleted: {e}",
                    path.display()
                ));
            }
        }
    }
}

const UNFINISHED_ENTRY_NOTICE: &str = "draft ledger: an entry cut short by a crash was dropped; a named draft may reappear as an Untitled draft";
const UNREADABLE_ENTRY_NOTICE: &str = "draft ledger: an unreadable entry was dropped; a named draft may reappear as an Untitled draft";

fn judge(
    entry: &Entry,
    conn: &mut Connection,
    fs: &dyn Vfs,
    liveness_check: &dyn Fn(i64, &str) -> bool,
    own_session: SessionId,
) -> Verdict {
    let on_disk = match fs.read(Path::new(&entry.path)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Verdict::Settled,
        Err(e) => return Verdict::Failed(format!("could not read {}: {e}", entry.path)),
    };
    let on_disk = if hash_bytes(&on_disk) == entry.hash {
        OnDisk::StillPublished(&entry.hash)
    } else {
        OnDisk::ChangedSince
    };
    let published = Published {
        row: DocId(entry.row),
        on_disk,
    };
    match crate::scratch::forget_published(conn, liveness_check, own_session, &published) {
        Ok(PublishedRow::Settled) => Verdict::Settled,
        Ok(PublishedRow::ClaimedByLiveSession) => Verdict::Deferred,
        Ok(PublishedRow::Differs) => Verdict::Handover {
            file_changed: matches!(published.on_disk, OnDisk::ChangedSince),
        },
        Err(e) => Verdict::Failed(format!("draft {} for {}: {e}", entry.row, entry.path)),
    }
}

fn lock_exclusive(file: &File) -> std::io::Result<()> {
    let ret = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if ret == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn ends_mid_line(file: &File) -> std::io::Result<bool> {
    let len = file.metadata()?.len();
    let Some(last) = len.checked_sub(1) else {
        return Ok(false);
    };
    let mut byte = [0u8; 1];
    file.read_exact_at(&mut byte, last)?;
    Ok(byte[0] != NEWLINE)
}
