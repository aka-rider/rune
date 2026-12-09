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

    pub fn seek_before(&self, cells: usize) -> ColumnStop {
        self.last_stop_where(|stop| stop.cells < cells)
    }

    pub(super) fn cells_before(&self, content: &str, spans: &[SyntaxSpan], byte: usize) -> usize {
        let from = self.last_stop_where(|stop| stop.byte <= byte);
        clusters_from(content, spans, from)
            .take_while(|(at, _)| at.byte < byte)
            .last()
            .map_or(from.cells, |(at, cluster)| {
                at.cells + grapheme_width_with_tab(cluster, at.cells)
            })
    }

    fn last_stop_where(&self, keep: impl Fn(&ColumnStop) -> bool) -> ColumnStop {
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
                index.cells_before(&text, &spans, byte),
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
            let stop = index.seek_before(cells);
            assert!(stop == ColumnStop::default() || stop.cells < cells);
            assert_eq!(stop.cells, walked_cells(&text, stop.byte));
            assert!(text.is_char_boundary(stop.span_byte));
        }
        assert_eq!(index.seek_before(0), ColumnStop::default());
        assert_ne!(index.seek_before(usize::MAX), ColumnStop::default());
    }

    #[test]
    fn a_short_or_empty_line_carries_no_stops_and_still_answers() {
        for text in ["", "abc"] {
            let spans = line(text);
            let index = ColumnIndex::new(text, &spans);
            assert_eq!(index, ColumnIndex::default());
            assert_eq!(index.cells_before(text, &spans, 2), walked_cells(text, 2));
        }
    }
}
