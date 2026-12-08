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
