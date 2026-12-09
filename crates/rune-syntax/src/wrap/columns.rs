use unicode_segmentation::UnicodeSegmentation;

use super::query::span_visible_len;
use super::width::grapheme_width_with_tab;
use crate::syntax::SyntaxSpan;

const STOP_SPACING_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ColumnStop {
    pub span: usize,
    pub span_byte: usize,
    pub byte: usize,
    pub cells: usize,
}

impl ColumnStop {
    pub fn offset(&self, spans: &[SyntaxSpan]) -> usize {
        match spans.get(self.span) {
            Some(span @ SyntaxSpan::Identical { .. }) => span.range().start + self.span_byte,
            Some(span) => span.range().start,
            None => spans.last().map_or(0, |span| span.range().end),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnIndex {
    stops: Vec<ColumnStop>,
}

impl ColumnIndex {
    pub(super) fn new(content: &str, spans: &[SyntaxSpan]) -> ColumnIndex {
        let len: usize = spans.iter().map(span_visible_len).sum();
        if len <= STOP_SPACING_BYTES {
            return ColumnIndex::default();
        }
        let mut stops = Vec::with_capacity(len / STOP_SPACING_BYTES);
        let mut last = 0usize;
        for (at, _) in clusters_from(content, spans, ColumnStop::default()) {
            let resumable = at.span_byte == 0
                || matches!(spans.get(at.span), Some(SyntaxSpan::Identical { .. }));
            if resumable && at.byte - last >= STOP_SPACING_BYTES {
                stops.push(at);
                last = at.byte;
            }
        }
        ColumnIndex { stops }
    }

    pub fn is_empty(&self) -> bool {
        self.stops.is_empty()
    }

    pub fn boundary_at_or_past(
        &self,
        content: &str,
        spans: &[SyntaxSpan],
        byte: usize,
    ) -> ColumnStop {
        let from = self.last_stop_where(|stop| stop.byte <= byte);
        first_boundary_reaching(content, spans, from, |at| at.byte >= byte)
    }

    pub fn boundary_at_or_past_offset(
        &self,
        content: &str,
        spans: &[SyntaxSpan],
        walked: ColumnStop,
        offset: usize,
    ) -> ColumnStop {
        let stop = self.last_stop_where(|stop| stop.offset(spans) <= offset);
        let from = if stop.byte > walked.byte {
            stop
        } else {
            walked
        };
        first_boundary_reaching(content, spans, from, |at| at.offset(spans) >= offset)
    }

    pub fn first_boundary_of_widest_column_within(
        &self,
        content: &str,
        spans: &[SyntaxSpan],
        cells: usize,
    ) -> ColumnStop {
        let from = self.last_stop_where(|stop| stop.cells <= cells);
        let widest = boundaries_from(content, spans, from)
            .take_while(|at| at.cells <= cells)
            .fold(
                from,
                |widest, at| if at.cells > widest.cells { at } else { widest },
            );
        let earlier = self.last_stop_where(|stop| stop.cells < widest.cells);
        boundaries_from(content, spans, earlier)
            .find(|at| at.cells == widest.cells)
            .unwrap_or(widest)
    }

    pub fn last_stop_where(&self, keep: impl Fn(&ColumnStop) -> bool) -> ColumnStop {
        let kept = self.stops.partition_point(keep);
        kept.checked_sub(1)
            .and_then(|i| self.stops.get(i))
            .copied()
            .unwrap_or_default()
    }
}

fn clusters_from<'a>(
    content: &'a str,
    spans: &'a [SyntaxSpan],
    from: ColumnStop,
) -> impl Iterator<Item = (ColumnStop, &'a str)> + 'a {
    let mut at = from;
    std::iter::from_fn(move || {
        loop {
            let text = spans.get(at.span)?.text(content);
            let cluster = text
                .get(at.span_byte..)
                .and_then(|rest| rest.graphemes(true).next());
            let Some(cluster) = cluster else {
                at.span += 1;
                at.span_byte = 0;
                continue;
            };
            let here = at;
            at.span_byte += cluster.len();
            at.byte += cluster.len();
            at.cells += grapheme_width_with_tab(cluster, here.cells);
            return Some((here, cluster));
        }
    })
}

fn first_boundary_reaching(
    content: &str,
    spans: &[SyntaxSpan],
    from: ColumnStop,
    reached: impl Fn(&ColumnStop) -> bool,
) -> ColumnStop {
    let mut last = from;
    for at in boundaries_from(content, spans, from) {
        if reached(&at) {
            return at;
        }
        last = at;
    }
    last
}

fn boundaries_from<'a>(
    content: &'a str,
    spans: &'a [SyntaxSpan],
    from: ColumnStop,
) -> impl Iterator<Item = ColumnStop> + 'a {
    let mut clusters = clusters_from(content, spans, from);
    let mut end = Some(from);
    std::iter::from_fn(move || match clusters.next() {
        Some((at, cluster)) => {
            end = Some(ColumnStop {
                span: at.span,
                span_byte: at.span_byte + cluster.len(),
                byte: at.byte + cluster.len(),
                cells: at.cells + grapheme_width_with_tab(cluster, at.cells),
            });
            Some(at)
        }
        None => end.take(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::scope::MarkdownScope;

    fn line(text: &str) -> Vec<SyntaxSpan> {
        vec![SyntaxSpan::identical(
            text,
            MarkdownScope::Text.into(),
            0..text.len(),
        )]
    }

    fn walked_cells(text: &str, byte: usize) -> usize {
        super::super::line_visual_col(text, byte)
    }

    #[test]
    fn a_long_line_answers_every_byte_like_a_walk_from_the_start() {
        let text = "a\u{4f60}\tb\u{0301}".repeat(STOP_SPACING_BYTES);
        let spans = line(&text);
        let index = ColumnIndex::new(&text, &spans);
        assert!(!index.stops.is_empty(), "a long line must carry stops");
        for byte in (0..=text.len()).step_by(7).chain([text.len(), usize::MAX]) {
            assert_eq!(
                index.boundary_at_or_past(&text, &spans, byte).cells,
                walked_cells(&text, byte),
                "byte {byte}"
            );
        }
    }

    #[test]
    fn a_seek_lands_on_a_stop_strictly_before_the_column() {
        let text = "\u{4f60}".repeat(STOP_SPACING_BYTES * 4);
        let spans = line(&text);
        let index = ColumnIndex::new(&text, &spans);
        for cells in [0, 1, 2047, 2048, 2049, usize::MAX] {
            let stop = index.last_stop_where(|stop| stop.cells < cells);
            assert!(stop == ColumnStop::default() || stop.cells < cells);
            assert_eq!(stop.cells, walked_cells(&text, stop.byte));
            assert!(text.is_char_boundary(stop.span_byte));
        }
        assert_eq!(index.last_stop_where(|_| false), ColumnStop::default());
        assert_ne!(
            index.last_stop_where(|stop| stop.cells < usize::MAX),
            ColumnStop::default()
        );
    }

    #[test]
    fn the_widest_column_within_lands_on_its_first_boundary_like_a_walk_from_the_start() {
        let text = "a\u{200b}\u{200b}\u{4f60}\t".repeat(STOP_SPACING_BYTES);
        let spans = line(&text);
        let index = ColumnIndex::new(&text, &spans);
        let mut walked = vec![(0usize, 0usize)];
        for (at, cluster) in text.grapheme_indices(true) {
            let cells = walked.last().unwrap().1;
            walked.push((
                at + cluster.len(),
                cells + grapheme_width_with_tab(cluster, cells),
            ));
        }
        let end = walked.last().unwrap().1;
        assert_eq!(end, walked_cells(&text, text.len()));
        for cells in (0..=end + 2).step_by(3) {
            let widest = walked
                .iter()
                .map(|&(_, c)| c)
                .filter(|&c| c <= cells)
                .max()
                .unwrap();
            let first = walked.iter().find(|&&(_, c)| c == widest).unwrap().0;
            let found = index.first_boundary_of_widest_column_within(&text, &spans, cells);
            assert_eq!((found.byte, found.cells), (first, widest), "cells {cells}");
        }
    }

    #[test]
    fn a_short_or_empty_line_carries_no_stops_and_still_answers() {
        for text in ["", "abc"] {
            let spans = line(text);
            let index = ColumnIndex::new(text, &spans);
            assert_eq!(index, ColumnIndex::default());
            assert_eq!(
                index.boundary_at_or_past(text, &spans, 2).cells,
                walked_cells(text, 2)
            );
        }
    }
}
