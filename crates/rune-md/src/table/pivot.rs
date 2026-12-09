//! Pivoted layout (WP4.S5): the last-resort layout for a table too wide to
//! render as any box at all — one BODY row becomes `n_cols` `"Label: Value"`
//! lines, no `│` anywhere. Split out of `layout.rs` on its own —
//! Pivoted's row builder shares `layout`'s
//! `FlatChar`/`group_runs` plumbing but is otherwise a distinct concern
//! from Grid geometry.

use super::CellSrc;
use super::layout::{FlatChar, group_runs};
use super::render::RenderedCell;
use crate::emit::style;
use rune_syntax::ScopeId;
use rune_syntax::wrap::grapheme_width;

/// Renders one BODY table row as `n_cols` `"  Label: Value"` lines (header/
/// separator rows are suppressed to nothing by the caller — this function
/// only ever sees a body row), with a `─`-filled horizontal rule inserted
/// BEFORE the whole group when `include_separator` (every record but the
/// first). No `│` anywhere: Pivoted abandons the box shape entirely.
///
/// Label characters carry `buf = None` (the `CELL-ORDER` fuzz invariant
/// forbids a row's real `buf_offset`s from decreasing, and a label comes
/// from the HEADER line while `body_cells` comes from THIS row's own line
/// — mixing them would go backwards; `None` is also the honest answer,
/// since a label isn't this row's own byte at all). Value
/// characters keep whatever real buffer offset `render_cell` resolved for
/// them — unlike Wrapped, which never keeps a real per-char mapping,
/// Pivoted preserves it verbatim.
///
/// A line longer than `width` display cells wraps onto hanging-indented
/// continuation rows (word-wise, else mid-word), so no row passes the pane.
///
/// Returns one `Vec` of runs per VISUAL row, top to bottom (the separator
/// rule first, if included, then each column's line and its continuation rows) — the caller takes
/// the first entry as row 1 (tiled onto the source line via
/// `table::row_spans`) and the rest as `TableRowInfo::extra_rows` (via
/// `table::extra_row_spans`, Gotcha 2: they claim no bytes).
pub fn pivot_rows(
    header_cells: &[RenderedCell],
    body_cells: &[RenderedCell],
    include_separator: bool,
    width: usize,
) -> Vec<Vec<(String, Vec<CellSrc>, ScopeId)>> {
    let label_scope = style::table_header_scope();
    let value_scope = style::table_scope();
    let sep_scope = style::table_separator_scope();

    let mut rows: Vec<Vec<(String, Vec<CellSrc>, ScopeId)>> = Vec::new();

    if include_separator {
        let mut flat = Vec::new();
        for _ in 0..width.max(1) {
            flat.push(FlatChar {
                ch: '─',
                buf: None,
                scope: sep_scope,
            });
        }
        rows.push(group_runs(&flat));
    }

    for (i, body_cell) in body_cells.iter().enumerate() {
        let label_text = header_cells
            .get(i)
            .map(|c| c.text.as_str())
            .filter(|t| !t.is_empty())
            .map_or_else(|| format!("Col{}", i + 1), str::to_string);

        let mut flat: Vec<FlatChar> = Vec::new();
        for ch in "  ".chars() {
            flat.push(FlatChar {
                ch,
                buf: None,
                scope: label_scope,
            });
        }
        for ch in label_text.chars() {
            flat.push(FlatChar {
                ch,
                buf: None,
                scope: label_scope,
            });
        }
        for ch in ": ".chars() {
            flat.push(FlatChar {
                ch,
                buf: None,
                scope: value_scope,
            });
        }
        for (ch, src) in body_cell.text.chars().zip(body_cell.src.iter()) {
            flat.push(FlatChar {
                ch,
                buf: src.buf,
                scope: value_scope,
            });
        }
        rows.extend(wrap_flat(flat, width).iter().map(|l| group_runs(l)));
    }

    rows
}

/// Continuation rows of a wrapped record are indented by this many cells
/// (less in a pane too narrow to spare them).
const HANGING_INDENT: usize = 4;

/// Breaks one `"  Label: Value"` line into visual rows of at most `width`
/// display cells: at the last space that fits, else mid-word. Continuation
/// rows start with a hanging indent of decorative (`buf = None`) spaces. A
/// `width` of 0 means "unknown" and leaves the line whole.
fn wrap_flat(flat: Vec<FlatChar>, width: usize) -> Vec<Vec<FlatChar>> {
    if width == 0 {
        return vec![flat];
    }
    let hang = HANGING_INDENT.min(width.saturating_sub(1) / 2);
    let Some(scope) = flat.first().map(|c| c.scope) else {
        return vec![flat];
    };
    let indent = || {
        (0..hang)
            .map(|_| FlatChar {
                ch: ' ',
                buf: None,
                scope,
            })
            .collect::<Vec<_>>()
    };
    let cell_width = |c: &FlatChar| grapheme_width(c.ch.encode_utf8(&mut [0; 4]));

    let mut lines: Vec<Vec<FlatChar>> = Vec::new();
    let mut line: Vec<FlatChar> = Vec::new();
    let mut line_width = 0usize;
    for c in flat {
        let w = cell_width(&c);
        if line_width + w > width {
            let break_at = line
                .iter()
                .rposition(|p| p.ch == ' ')
                .filter(|&at| at >= hang && c.ch != ' ');
            let mut rest = match break_at {
                Some(at) => {
                    let mut tail = line.split_off(at);
                    tail.remove(0);
                    tail
                }
                None => Vec::new(),
            };
            lines.push(std::mem::take(&mut line));
            line = indent();
            line.append(&mut rest);
            line_width = line.iter().map(cell_width).sum();
        }
        if c.ch == ' ' && line_width == hang && !lines.is_empty() {
            continue;
        }
        line_width += w;
        line.push(c);
    }
    lines.push(line);
    lines
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn rendered(text: &str, start_buf: Option<u32>) -> RenderedCell {
        let src = (0..text.chars().count() as u32)
            .map(|i| CellSrc {
                buf: start_buf.map(|b| b + i),
                scope: ScopeId(0),
            })
            .collect();
        RenderedCell {
            text: text.to_string(),
            src,
        }
    }

    #[test]
    fn first_record_has_no_leading_separator() {
        let header = vec![rendered("Name", None)];
        let body = vec![rendered("Alice", Some(10))];
        let rows = pivot_rows(&header, &body, false, 20);
        assert_eq!(rows.len(), 1, "no separator row for the first record");
        let text: String = rows[0].iter().map(|(t, _, _)| t.as_str()).collect();
        assert_eq!(text, "  Name: Alice");
        assert!(!text.contains('│'));
    }

    #[test]
    fn later_record_gets_a_leading_rule_of_the_requested_width() {
        let header = vec![rendered("Name", None)];
        let body = vec![rendered("Bob", Some(10))];
        let rows = pivot_rows(&header, &body, true, 12);
        assert_eq!(rows.len(), 2, "one rule row, then one label:value row");
        let rule: String = rows[0].iter().map(|(t, _, _)| t.as_str()).collect();
        assert_eq!(rule, "─".repeat(12));
    }

    #[test]
    fn label_characters_are_decorative_value_characters_keep_real_offsets() {
        let header = vec![rendered("Name", None)];
        let body = vec![rendered("Alice", Some(10))];
        let rows = pivot_rows(&header, &body, false, 20);
        // The whole "  Name: " prefix (label) must be buf=None; "Alice"
        // (value) keeps the real offsets `rendered` assigned it.
        let mut seen_real = false;
        for (text, src, _) in &rows[0] {
            for (ch, s) in text.chars().zip(src.iter()) {
                if ch.is_alphabetic() && "Alice".contains(ch) && s.buf.is_some() {
                    seen_real = true;
                }
            }
        }
        assert!(seen_real, "value chars must keep a real buf offset");
    }

    fn row_texts(rows: &[Vec<(String, Vec<CellSrc>, ScopeId)>]) -> Vec<String> {
        rows.iter()
            .map(|row| row.iter().map(|(t, _, _)| t.as_str()).collect())
            .collect()
    }

    #[test]
    fn a_long_value_wraps_at_spaces_and_every_row_fits_the_width() {
        let header = vec![rendered("Name", None)];
        let body = vec![rendered("alpha beta gamma delta epsilon", Some(10))];
        let rows = row_texts(&pivot_rows(&header, &body, false, 16));
        assert!(rows.len() > 1, "{rows:?}");
        for row in &rows {
            assert!(row.chars().count() <= 16, "{row:?} overflows");
        }
        let words: Vec<&str> = rows.iter().flat_map(|r| r.split_whitespace()).collect();
        assert_eq!(
            words,
            ["Name:", "alpha", "beta", "gamma", "delta", "epsilon"]
        );
    }

    #[test]
    fn an_unbreakable_value_is_hard_broken_to_the_width() {
        let header = vec![rendered("k", None)];
        let body = vec![rendered("abcdefghijklmnopqrstuvwxyz", Some(0))];
        let rows = row_texts(&pivot_rows(&header, &body, false, 10));
        for row in &rows {
            assert!(row.chars().count() <= 10, "{row:?} overflows");
        }
        let letters: String = rows
            .iter()
            .flat_map(|r| r.chars())
            .filter(|c| *c != ' ')
            .collect();
        assert_eq!(letters, "k:abcdefghijklmnopqrstuvwxyz");
    }

    #[test]
    fn continuation_rows_keep_each_value_chars_real_offset() {
        let header = vec![rendered("k", None)];
        let body = vec![rendered("aa bb cc dd", Some(100))];
        let rows = pivot_rows(&header, &body, false, 9);
        let offsets: Vec<u32> = rows
            .iter()
            .flatten()
            .flat_map(|(text, src, _)| text.chars().zip(src).filter(|(c, _)| *c != ' '))
            .filter_map(|(_, s)| s.buf)
            .collect();
        assert_eq!(offsets, [100, 101, 103, 104, 106, 107, 109, 110]);
    }

    #[test]
    fn missing_header_label_falls_back_to_col_n() {
        let body = vec![rendered("x", Some(0))];
        let rows = pivot_rows(&[], &body, false, 20);
        let text: String = rows[0].iter().map(|(t, _, _)| t.as_str()).collect();
        assert_eq!(text, "  Col1: x");
    }
}
