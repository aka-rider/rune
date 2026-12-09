#[cfg(test)]
mod cursor_tests;
mod graphics;
mod replica;
mod save_state;
pub(crate) mod sync;
#[cfg(test)]
mod tests;

pub use crate::read_only::ReadOnly;
pub(crate) use replica::{Backing, PendingStep, Replica, ScratchRow};
pub(crate) use save_state::PublishParams;
pub use save_state::{SaveCapture, SavePhase, SaveTicket};
use save_state::{SaveState, SaveTicketMint};

use std::num::NonZeroU64;
use std::path::Path;
use std::sync::Arc;

use rune_core::assert_invariant;
use rune_core::buffer::{Buffer, clamp_to_char_boundary};
use rune_core::coords::BufferOffset;
use rune_core::cursor::{Cursor, CursorId, CursorSet};
use rune_core::undo::{EditKind, Journal, Step};
use rune_md::element::doc::{DocMachine, ViewSnapshots};
use rune_md::icons::IconSet;
use rune_syntax::DocumentKind;
use rune_syntax::element::ByteRange;

use crate::db::DocDb;
pub use crate::document_support::Hydration;
use crate::document_support::kind_for;
use crate::highlight::HighlightState;
use crate::viewport::Viewport;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct DocumentId(pub(crate) NonZeroU64);

pub struct Document {
    buffer: Buffer,
    cursors: CursorSet,
    reveal_cursor: CursorId,
    pub doc: DocMachine,
    pub viewport: Viewport,
    pub focused: bool,
    pub reveal_engaged: bool,
    pub(crate) search_reveal_offsets: Vec<usize>,
    pub journal: Journal,
    pub read_only: ReadOnly,
    pub pinned: bool,
    file_path: Option<crate::resolved::ResolvedPath>,
    file_id: Option<rune_vfs::FileId>,
    pub saved_version: u64,
    pub(crate) saved_content: Arc<str>,
    save: SaveState,
    next_save_ticket: SaveTicketMint,
    pub view: Option<ViewSnapshots>,
    pub(crate) replica: Replica,
    pub display_name: Option<String>,
    pub catalogue: Vec<rune_nav::Ref>,
    pub reading_link_focus: Option<ByteRange>,
    pub kind: DocumentKind,
    pub kind_pinned: bool,
    pub icons: IconSet,
    pub highlight: HighlightState,
    graphics: crate::graphics::Graphics,
    pub last_sync: Option<rune_db::SyncKind>,
    pub nlink: Option<i64>,
    pub(crate) awaiting_row: Option<RowWait>,
    pub(crate) handover: Option<crate::draft_handover::Handover>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowWait {
    pub(crate) holder: DocumentId,
    pub(crate) row: i64,
}

impl Document {
    pub fn is_read_only(&self) -> bool {
        !matches!(self.read_only, ReadOnly::No)
    }

    pub fn has_insertion_point(&self) -> bool {
        self.focused && !self.is_read_only()
    }

    pub fn reveals_under_cursor(&self) -> bool {
        self.reveal_engaged && !self.is_read_only()
    }

    pub fn shows_selection(&self) -> bool {
        self.focused
    }

    pub(crate) fn set_search_reveal_offsets(&mut self, offsets: Vec<usize>) {
        self.search_reveal_offsets = offsets;
    }

    pub fn has_reloadable_graphics(&self) -> bool {
        self.image().is_some()
            || self
                .embeds()
                .is_some_and(super::graphics::EmbedSet::has_wedged)
    }

    pub fn save_in_flight(&self) -> bool {
        !self.save.is_idle()
    }

    pub fn doc_db(&self) -> Option<&DocDb> {
        self.replica.doc_db()
    }

    pub fn doc_db_mut(&mut self) -> Option<&mut DocDb> {
        self.replica.doc_db_mut()
    }

    pub fn is_store_bound(&self) -> bool {
        self.replica.is_bound()
    }

    #[cfg(any(test, feature = "testgrid"))]
    pub fn set_doc_db_for_test(&mut self, db: DocDb) {
        self.replica = Replica::Bound(db);
    }
}

impl Document {
    pub fn new(buffer: Buffer) -> Document {
        let saved_version = buffer.version();
        let saved_content: Arc<str> = Arc::from(buffer.content());
        Document {
            buffer,
            cursors: CursorSet::new(0),
            reveal_cursor: CursorId::FIRST,
            doc: DocMachine::new(),
            viewport: Viewport::default(),
            focused: true,
            reveal_engaged: true,
            search_reveal_offsets: Vec::new(),
            journal: Journal::new(),
            read_only: ReadOnly::No,
            file_path: None,
            file_id: None,
            saved_version,
            saved_content,
            save: SaveState::default(),
            next_save_ticket: SaveTicketMint::default(),
            view: None,
            replica: Replica::Detached(Backing::Draft, ScratchRow::Absent),
            display_name: None,
            catalogue: Vec::new(),
            reading_link_focus: None,
            kind: DocumentKind::Markdown,
            kind_pinned: false,
            icons: IconSet::unicode(),
            highlight: HighlightState::default(),
            graphics: crate::graphics::Graphics::None,
            last_sync: None,
            nlink: None,
            awaiting_row: None,
            handover: None,
            pinned: false,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.differs_from(self.saved_version, &self.saved_content)
            || self
                .save
                .capture()
                .is_some_and(|capture| self.differs_from(capture.version, &capture.content))
    }

    fn differs_from(&self, version: u64, content: &str) -> bool {
        self.buffer.version() != version && self.buffer.content() != content
    }

    pub fn begin_save(&mut self, version: u64, content: Arc<str>) -> SaveTicket {
        self.journal.seal();
        let ticket = self.next_save_ticket.mint();
        self.save.begin_direct(ticket, version, content);
        ticket
    }

    pub fn save_phase(&self) -> SavePhase {
        self.save.phase()
    }

    pub(crate) fn begin_prepare(
        &mut self,
        version: u64,
        content: Arc<str>,
        params: PublishParams,
        prep_op: u64,
    ) -> SaveTicket {
        self.journal.seal();
        let ticket = self.next_save_ticket.mint();
        self.save
            .begin_prepare(ticket, version, content, params, prep_op);
        ticket
    }

    pub(crate) fn prep_op(&self) -> Option<u64> {
        self.save.prep_op()
    }

    pub(crate) fn preparing_mode(&self) -> Option<crate::save::SaveMode> {
        self.save.preparing_mode()
    }

    pub fn save_ticket(&self) -> Option<SaveTicket> {
        self.save.ticket()
    }

    pub(crate) fn begin_publishing(&mut self) -> Option<(SaveTicket, Arc<str>, PublishParams)> {
        self.save
            .advance_to_publishing()
            .map(|(ticket, capture, params)| (ticket, capture.content, params))
    }

    pub(crate) fn is_publishing(&self) -> bool {
        self.save.is_publishing()
    }

    #[must_use]
    pub(crate) fn begin_recording(&mut self, record_op: u64, published: bool) -> bool {
        self.save.advance_to_recording(record_op, published)
    }

    pub fn record_op(&self) -> Option<u64> {
        self.save.record_op()
    }

    pub fn bind_target(&self) -> Option<&crate::resolved::ResolvedPath> {
        self.save.bind_target()
    }

    pub(crate) fn take_bind_target(&mut self) -> Option<crate::resolved::ResolvedPath> {
        self.save.take_bind_target()
    }

    pub fn finish_save_ok(&mut self, version: u64) -> bool {
        let Some(capture) = self.save.resolve() else {
            return false;
        };
        if capture.version == version && capture.version > self.saved_version {
            self.saved_version = capture.version;
            self.saved_content = capture.content;
            true
        } else {
            false
        }
    }

    pub fn abandon_save(&mut self) {
        self.save.resolve();
    }

    pub(crate) fn adopt_saved(&mut self, version: u64, content: Arc<str>) {
        self.saved_version = version;
        self.saved_content = content;
    }

    pub(crate) fn adopt_disk_text(&mut self, content: &str) {
        self.saved_content = Arc::from(content);
    }

    pub fn cursors(&self) -> &CursorSet {
        &self.cursors
    }

    pub fn move_cursors_closing_undo_group(&mut self, cursors: CursorSet) {
        self.seat_cursors(cursors);
        self.journal.seal();
    }

    fn seat_cursors(&mut self, cursors: CursorSet) {
        let buffer = &self.buffer;
        assert_invariant!(
            cursors.all().iter().all(|c| {
                let content = buffer.content();
                [c.position.get(), c.anchor.get()]
                    .into_iter()
                    .all(|at| content.is_char_boundary(at))
            }),
            || format!(
                "move_cursors_closing_undo_group given a cursor outside the {}-byte buffer or inside a character: {:?}",
                buffer.len(),
                cursors.all()
            )
        );
        let next = cursors.map(|c| buffer.outside_crlf_pair(c));
        self.reveal_cursor = sync::revealed_by_change(&self.cursors, &next, self.reveal_cursor);
        self.cursors = next;
    }

    pub(crate) fn reveal_cursor(&self) -> Cursor {
        self.cursors
            .all()
            .iter()
            .find(|c| c.id == self.reveal_cursor)
            .copied()
            .unwrap_or_else(|| self.cursors.primary())
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn install(&mut self, buffer: Buffer, cursors: CursorSet) {
        self.buffer = buffer;
        self.seat_cursors(cursors);
    }

    pub fn pending_save_version(&self) -> Option<u64> {
        self.save.pending_version()
    }

    pub fn hydrate(
        &mut self,
        disk_content: &str,
        recovered: &str,
        journaled_cursors: &[Cursor],
    ) -> Hydration {
        let hydration = Hydration::of(disk_content, recovered);
        if hydration.installed_draft() {
            let step = self.swap_in_recovered(recovered, journaled_cursors);
            self.journal.push(step);
        }
        hydration
    }

    pub fn accepts_history(&self) -> bool {
        !self.replica.is_bound() && self.journal.is_empty()
    }

    pub fn restore_lineage(
        &mut self,
        disk_content: &str,
        content: &str,
        journaled_cursors: &[Cursor],
        journal: Journal,
    ) -> Hydration {
        let hydration = Hydration::of(disk_content, content);
        if hydration.installed_draft() {
            self.swap_in_recovered(content, journaled_cursors);
        }
        self.journal = journal;
        self.journal.seal();
        hydration
    }

    fn swap_in_recovered(&mut self, recovered: &str, journaled_cursors: &[Cursor]) -> Step {
        let (new_buffer, applied) = self.buffer.replaced_wholly(recovered);
        let cursors_before = self.cursors.all().to_vec();
        let seat = |c: Cursor| {
            let position = clamp_to_char_boundary(recovered, c.position.get());
            let anchor = clamp_to_char_boundary(recovered, c.anchor.get());
            Cursor {
                position: BufferOffset(position),
                anchor: BufferOffset(anchor),
                ..c
            }
        };
        let seated = if journaled_cursors.is_empty() {
            self.cursors.map(seat)
        } else {
            let seated: Vec<Cursor> = journaled_cursors.iter().copied().map(seat).collect();
            CursorSet::new_from(&seated)
        };
        self.install(new_buffer, seated);
        self.measure_desired_cols();
        Step {
            edits: vec![applied],
            cursors_before,
            cursors_after: self.cursors.all().to_vec(),
            kind: EditKind::Other,
            seals_before: false,
        }
    }

    pub fn file_name(&self) -> &str {
        if let Some(name) = self.display_name.as_deref() {
            return name;
        }
        self.file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("[No Name]")
    }

    pub fn file_id(&self) -> Option<rune_vfs::FileId> {
        self.file_id
    }

    pub fn record_file_id(&mut self, file_id: Option<rune_vfs::FileId>) {
        self.file_id = file_id;
    }

    pub fn path(&self) -> Option<&Path> {
        self.file_path.as_deref()
    }

    pub fn is_blank_draft(&self) -> bool {
        self.path().is_none() && self.image().is_none() && rune_db::is_blank(self.buffer.content())
    }

    pub fn resolved_path(&self) -> Option<&crate::resolved::ResolvedPath> {
        self.file_path.as_ref()
    }

    pub fn new_bound(buffer: Buffer, path: crate::resolved::ResolvedPath) -> Document {
        let mut document = Document::new(buffer);
        document.seat_path(path);
        document
    }

    pub(crate) fn rebind_path(
        &mut self,
        path: crate::resolved::ResolvedPath,
        _rekey: crate::document_map::PathRekey,
    ) {
        self.seat_path(path);
    }

    pub(crate) fn unbind_path(&mut self, _rekey: crate::document_map::PathRekey) {
        let Some(path) = self.file_path.take() else {
            return;
        };
        self.file_id = None;
        if self.display_name.is_none() {
            self.display_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned);
        }
    }

    fn seat_path(&mut self, path: crate::resolved::ResolvedPath) {
        if !self.kind_pinned {
            let kind = kind_for(Some(path.as_path()), self.buffer.content());
            self.kind = kind;
            self.doc.set_kind(self.kind);
        }
        self.replica.file_now_exists();
        self.file_path = Some(path);
        self.display_name = None;
    }
}
