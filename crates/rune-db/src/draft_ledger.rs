use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rune_vfs::Vfs;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::ids::{DocId, SessionId};
use crate::observation::hash_bytes;
use crate::scratch::{Published, PublishedRow};

pub(crate) const LEDGER_SUFFIX: &str = "-draft-ledger";
const LEDGER_MODE: u32 = 0o600;
const NEWLINE: u8 = b'\n';

#[derive(Clone, Debug)]
pub(crate) struct DraftLedger {
    path: PathBuf,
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
    Failed(String),
}

impl DraftLedger {
    pub(crate) fn beside(db_path: &Path) -> DraftLedger {
        DraftLedger {
            path: crate::versioning::sidecar_path(db_path, LEDGER_SUFFIX),
        }
    }

    pub(crate) fn record(&self, row: DocId, named: &Path, published: &[u8]) -> Result<(), Error> {
        let entry = Entry {
            row: row.0,
            path: crate::paths::to_db_string(named)?,
            hash: hash_bytes(published),
        };
        let mut line = serde_json::to_vec(&entry)
            .map_err(|e| Error::Invalid(format!("draft ledger entry: {e}")))?;
        line.push(NEWLINE);
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .mode(LEDGER_MODE)
            .open(&self.path)?;
        lock_exclusive(&file)?;
        if ends_mid_line(&file)? {
            file.write_all(&[NEWLINE])?;
        }
        file.write_all(&line)?;
        file.sync_all()?;
        if let Some(dir) = self.path.parent() {
            File::open(dir)?.sync_all()?;
        }
        Ok(())
    }

    pub(crate) fn settle(
        &self,
        conn: &mut Connection,
        fs: &dyn Vfs,
        liveness_check: &dyn Fn(i64, &str) -> bool,
        own_session: SessionId,
    ) -> Vec<String> {
        let mut notices = Vec::new();
        if let Err(e) = self.settle_into(conn, fs, liveness_check, own_session, &mut notices) {
            notices.push(format!(
                "draft ledger at {} could not be settled: {e}",
                self.path.display()
            ));
        }
        notices
    }

    fn settle_into(
        &self,
        conn: &mut Connection,
        fs: &dyn Vfs,
        liveness_check: &dyn Fn(i64, &str) -> bool,
        own_session: SessionId,
        notices: &mut Vec<String>,
    ) -> Result<(), Error> {
        let mut file = match OpenOptions::new().read(true).write(true).open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        lock_exclusive(&file)?;
        let mut raw = Vec::new();
        file.read_to_end(&mut raw)?;
        if raw.is_empty() {
            return Ok(());
        }
        let cut = raw
            .iter()
            .rposition(|b| *b == NEWLINE)
            .map_or(0, |end| end + 1);
        let (complete, torn) = raw.split_at_checked(cut).unwrap_or((&[], &raw));
        if !torn.is_empty() {
            notices.push(UNFINISHED_ENTRY_NOTICE.to_string());
        }
        let mut kept = Vec::new();
        for line in complete.split(|b| *b == NEWLINE).filter(|l| !l.is_empty()) {
            let Ok(entry) = serde_json::from_slice::<Entry>(line) else {
                notices.push(UNREADABLE_ENTRY_NOTICE.to_string());
                continue;
            };
            match judge(&entry, conn, fs, liveness_check, own_session) {
                Verdict::Settled => {}
                Verdict::Deferred => kept.push(line),
                Verdict::Failed(reason) => {
                    notices.push(format!(
                        "a named draft may reappear as an Untitled draft: {reason}"
                    ));
                    kept.push(line);
                }
            }
        }
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        for line in kept {
            file.write_all(line)?;
            file.write_all(&[NEWLINE])?;
        }
        file.sync_all()?;
        Ok(())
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
    if hash_bytes(&on_disk) != entry.hash {
        return Verdict::Settled;
    }
    let published = Published {
        row: DocId(entry.row),
        hash: &entry.hash,
    };
    match crate::scratch::forget_published(conn, liveness_check, own_session, &published) {
        Ok(PublishedRow::Settled) => Verdict::Settled,
        Ok(PublishedRow::ClaimedByLiveSession) => Verdict::Deferred,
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
