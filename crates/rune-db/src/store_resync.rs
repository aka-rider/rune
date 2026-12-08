use crate::Error;
use crate::ids::{BindingToken, DocId};
use crate::store::Store;
use crate::token_state::TokenOrigin;
use crate::writer::OpKind;

impl Store {
    pub fn resync_content(
        &self,
        doc_id: DocId,
        token: BindingToken,
        token_origin: &TokenOrigin,
        content: &str,
    ) -> Result<u64, Error> {
        let now = self.now();
        self.enqueue(OpKind::Resync {
            session_id: self.session_id,
            now,
            doc_id,
            content: content.to_string(),
            token,
            token_origin: token_origin.clone(),
        })
    }

    #[cfg(feature = "test-support")]
    pub fn set_busy_timeout_for_test(&self, timeout: std::time::Duration) -> Result<u64, Error> {
        self.enqueue(OpKind::SetBusyTimeout(timeout))
    }
}

#[cfg(feature = "test-support")]
pub struct WriterStall {
    release: std::sync::mpsc::Sender<()>,
    queued: usize,
}

#[cfg(feature = "test-support")]
impl WriterStall {
    pub fn release(self) -> usize {
        let WriterStall { release, queued } = self;
        drop(release);
        queued
    }
}

#[cfg(feature = "test-support")]
impl Store {
    pub fn stall_writer_for_test(&self) -> Result<WriterStall, Error> {
        let (release, parked) = std::sync::mpsc::channel();
        let (entered, parking) = std::sync::mpsc::channel();
        self.enqueue(OpKind::ParkUntilReleased {
            entered,
            release: parked,
        })?;
        parking.recv().map_err(|_| Error::WriterGone)?;
        let mut queued = 1;
        loop {
            let (entered, _) = std::sync::mpsc::channel();
            let (released, filler) = std::sync::mpsc::channel();
            drop(released);
            match self.enqueue(OpKind::ParkUntilReleased {
                entered,
                release: filler,
            }) {
                Ok(_) => queued += 1,
                Err(Error::WriterQueueFull) => return Ok(WriterStall { release, queued }),
                Err(other) => return Err(other),
            }
        }
    }
}
