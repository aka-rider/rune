use std::borrow::Cow;
use std::fmt;

use crate::codec;

mod lineindex;
mod trailing;

use lineindex::LineStarts;
pub use lineindex::line_starts;
pub use trailing::trailing_whitespace_edits;

pub(crate) fn check_char_boundary(content: &str, offset: usize) -> Result<(), BufferError> {
    if content.is_char_boundary(offset) {
        Ok(())
    } else {
        Err(BufferError::SplitsRune { offset })
    }
}

pub(crate) fn snap_char_boundary(content: &str, offset: usize) -> usize {
    content.floor_char_boundary(offset)
}

pub fn clamp_to_char_boundary(content: &str, offset: usize) -> usize {
    snap_char_boundary(content, offset.min(content.len()))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub insert: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppliedEdit {
    pub start: usize,
    pub end: usize,
    pub deleted: String,
    pub insert: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BufferError {
    EditsNotSortedOrOverlapping,
    OutOfBounds {
        start: usize,
        end: usize,
        len: usize,
    },
    SplitsRune {
        offset: usize,
    },
    DuplicateEditStart {
        start: usize,
    },
    DeletedTextMismatch {
        start: usize,
    },
}

impl fmt::Display for BufferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BufferError::EditsNotSortedOrOverlapping => {
                write!(f, "edits must be non-overlapping and sorted descending")
            }
            BufferError::OutOfBounds { start, end, len } => {
                write!(f, "edit out of bounds: [{start},{end}) len={len}")
            }
            BufferError::SplitsRune { offset } => {
                write!(f, "edit splits a rune at byte offset {offset}")
            }
            BufferError::DuplicateEditStart { start } => {
                write!(f, "two edits collide on post-edit start {start}")
            }
            BufferError::DeletedTextMismatch { start } => {
                write!(
                    f,
                    "recorded deleted text differs from the buffer at {start}"
                )
            }
        }
    }
}

impl std::error::Error for BufferError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Buffer {
    content: String,
    line_starts: LineStarts,
    version: u64,
}

impl Default for Buffer {
    fn default() -> Buffer {
        Buffer::new("")
    }
}

impl Buffer {
    pub fn new(content: impl Into<String>) -> Buffer {
        let content = content.into();
        let line_starts = LineStarts::from_full(lineindex::line_starts(&content));
        Buffer {
            content,
            line_starts,
            version: 1,
        }
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Buffer {
        Buffer::new(codec::decode(bytes))
    }

    pub fn disk_bytes(&self) -> Cow<'_, [u8]> {
        codec::encode(&self.content)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.content.len()
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    pub fn slice(&self, start: usize, end: usize) -> Option<&str> {
        self.content.get(start..end)
    }

    pub fn byte(&self, offset: usize) -> Option<u8> {
        self.content.as_bytes().get(offset).copied()
    }

    pub fn rune_at(&self, offset: usize) -> Option<(char, usize)> {
        let c = self.content.get(offset..)?.chars().next()?;
        Some((c, c.len_utf8()))
    }

    pub fn insert(&self, offset: usize, text: &str) -> Result<Buffer, BufferError> {
        self.replace(offset, offset, text)
    }

    pub fn delete(&self, start: usize, end: usize) -> Result<Buffer, BufferError> {
        self.replace(start, end, "")
    }

    pub fn replace(&self, start: usize, end: usize, text: &str) -> Result<Buffer, BufferError> {
        let edit = Edit {
            start,
            end,
            insert: text.to_string(),
        };
        let mut next = self.clone();
        next.apply_edits_in_place(&SortedEdits::single(edit))?;
        Ok(next)
    }

    pub fn replaced_wholly(&self, text: &str) -> (Buffer, AppliedEdit) {
        let buffer = Buffer {
            content: text.to_string(),
            line_starts: LineStarts::from_full(lineindex::line_starts(text)),
            version: self.version + 1,
        };
        let applied = AppliedEdit {
            start: 0,
            end: text.len(),
            deleted: self.content.clone(),
            insert: text.to_string(),
        };
        (buffer, applied)
    }

    pub fn apply_edits(
        &self,
        edits: &SortedEdits,
    ) -> Result<(Buffer, Vec<AppliedEdit>), BufferError> {
        let mut next = self.clone();
        next.apply_edits_in_place(edits)?;
        let applied = applied_edits(&self.content, edits.as_slice())?;
        Ok((next, applied))
    }

    pub fn apply_edits_in_place(&mut self, edits: &SortedEdits) -> Result<(), BufferError> {
        let edits = edits.as_slice();
        if edits.is_empty() {
            return Ok(());
        }
        check_batch(&self.content, edits)?;
        let line_starts = self.update_line_starts(edits);
        splice(&mut self.content, edits)?;
        self.line_starts = line_starts;
        self.version += 1;
        Ok(())
    }
}

fn check_batch(content: &str, edits: &[Edit]) -> Result<(), BufferError> {
    let len = content.len();
    for e in edits {
        if e.end > len || e.start > e.end {
            return Err(BufferError::OutOfBounds {
                start: e.start,
                end: e.end,
                len,
            });
        }
        check_char_boundary(content, e.start)?;
        check_char_boundary(content, e.end)?;
    }
    if !is_sorted_descending_non_overlapping(edits) {
        return Err(BufferError::EditsNotSortedOrOverlapping);
    }
    match duplicate_start(post_edit_starts(edits)) {
        Some(start) => Err(BufferError::DuplicateEditStart { start }),
        None => Ok(()),
    }
}

fn splice(content: &mut String, edits: &[Edit]) -> Result<(), BufferError> {
    if let [e] = edits {
        content.replace_range(e.start..e.end, &e.insert);
        return Ok(());
    }
    let len = content.len();
    let net_change: isize = edits
        .iter()
        .map(|e| edit_delta(e.end - e.start, e.insert.len()))
        .sum();
    let mut spliced = String::with_capacity(len.saturating_add_signed(net_change));
    let mut last_end = 0usize;
    for e in edits.iter().rev() {
        let kept = content
            .get(last_end..e.start)
            .ok_or(BufferError::OutOfBounds {
                start: last_end,
                end: e.start,
                len,
            })?;
        spliced.push_str(kept);
        spliced.push_str(&e.insert);
        last_end = e.end;
    }
    let tail = content.get(last_end..).ok_or(BufferError::OutOfBounds {
        start: last_end,
        end: len,
        len,
    })?;
    spliced.push_str(tail);
    *content = spliced;
    Ok(())
}

fn applied_edits(content: &str, edits: &[Edit]) -> Result<Vec<AppliedEdit>, BufferError> {
    let mut applied = edits
        .iter()
        .rev()
        .zip(post_edit_starts(edits))
        .map(|(e, start)| {
            let deleted = content
                .get(e.start..e.end)
                .ok_or(BufferError::OutOfBounds {
                    start: e.start,
                    end: e.end,
                    len: content.len(),
                })?;
            Ok(AppliedEdit {
                start,
                end: start + e.insert.len(),
                deleted: deleted.to_string(),
                insert: e.insert.clone(),
            })
        })
        .collect::<Result<Vec<_>, BufferError>>()?;
    applied.reverse();
    Ok(applied)
}

pub fn edit_delta(deleted_len: usize, insert_len: usize) -> isize {
    insert_len as isize - deleted_len as isize
}

pub(crate) fn duplicate_applied_start(applied: &[AppliedEdit]) -> Option<usize> {
    duplicate_start(applied.iter().map(|a| a.start).collect())
}

fn post_edit_starts(edits: &[Edit]) -> Vec<usize> {
    let mut shift: isize = 0;
    edits
        .iter()
        .rev()
        .map(|e| {
            let start = e.start.saturating_add_signed(shift);
            shift += edit_delta(e.end - e.start, e.insert.len());
            start
        })
        .collect()
}

fn duplicate_start(mut starts: Vec<usize>) -> Option<usize> {
    starts.sort_unstable();
    starts
        .windows(2)
        .find(|w| w.first() == w.get(1))
        .and_then(|w| w.first().copied())
}

fn is_sorted_descending_non_overlapping(edits: &[Edit]) -> bool {
    edits.windows(2).all(|w| match (w.first(), w.get(1)) {
        (Some(a), Some(b)) => a.start >= b.end,
        _ => true,
    })
}

fn clone_and_sort_edits_descending(edits: &[Edit]) -> Vec<Edit> {
    let mut cloned = edits.to_vec();
    cloned.sort_by(|a, b| b.start.cmp(&a.start).then(b.end.cmp(&a.end)));
    cloned
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SortedEdits(Vec<Edit>);

impl SortedEdits {
    pub fn sort(edits: &[Edit]) -> SortedEdits {
        SortedEdits(clone_and_sort_edits_descending(edits))
    }

    pub fn single(edit: Edit) -> SortedEdits {
        SortedEdits(vec![edit])
    }

    pub fn validate(edits: Vec<Edit>) -> Result<SortedEdits, BufferError> {
        if is_sorted_descending_non_overlapping(&edits) {
            Ok(SortedEdits(edits))
        } else {
            Err(BufferError::EditsNotSortedOrOverlapping)
        }
    }

    pub fn as_slice(&self) -> &[Edit] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
mod tests;
