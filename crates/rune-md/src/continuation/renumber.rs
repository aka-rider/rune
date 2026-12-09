use std::ops::Range;

use super::prefix::{Delim, MAX_ORDERED, Marker, MarkerKind, Prefix, format_number, parse_prefix};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sibling {
    pub line: usize,
    pub range: Range<usize>,
    from: u32,
    width: usize,
}

impl Sibling {
    pub fn text_shifted_by(&self, shift: u32) -> String {
        let number = self.from.saturating_add(shift).min(MAX_ORDERED);
        format_number(number, self.width)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    quote_depth: usize,
    column: usize,
    delim: Delim,
    first_line: usize,
    first_expected: u32,
    end_line: usize,
    siblings: Vec<Sibling>,
}

enum Step {
    Skip,
    Take(Sibling),
    End,
}

impl Run {
    pub fn scan<'a>(
        of: &Prefix,
        first_line: usize,
        following: impl IntoIterator<Item = &'a str>,
    ) -> Option<Run> {
        let (item, n, delim) = ordered(of)?;
        let first_expected = n + 1;
        let mut expected = first_expected;
        let mut siblings = Vec::new();
        let mut end_line = first_line;
        for (offset, text) in following.into_iter().enumerate() {
            match step(of, item, delim, expected, first_line + offset, text) {
                Step::Skip => {}
                Step::Take(sibling) => {
                    expected = sibling.from + 1;
                    siblings.push(sibling);
                }
                Step::End => break,
            }
            end_line = first_line + offset + 1;
        }
        Some(Run {
            quote_depth: of.quote.depth,
            column: item.column,
            delim,
            first_line,
            first_expected,
            end_line,
            siblings,
        })
    }

    pub fn siblings(&self) -> &[Sibling] {
        &self.siblings
    }

    pub fn ends_before(&self, first_line: usize) -> bool {
        self.end_line < first_line
    }

    pub fn first_shifted_by(&self, of: &Prefix, first_line: usize) -> Option<usize> {
        let (item, n, delim) = ordered(of)?;
        let reaches = (self.first_line..=self.end_line).contains(&first_line);
        let same_list =
            of.quote.depth == self.quote_depth && item.column == self.column && delim == self.delim;
        let before = self.siblings.partition_point(|s| s.line < first_line);
        let expected = self
            .first_expected
            .checked_add(u32::try_from(before).ok()?)?;
        (reaches && same_list && expected == n.checked_add(1)?).then_some(before)
    }
}

fn ordered(of: &Prefix) -> Option<(&Marker, u32, Delim)> {
    let item = of.marker.as_ref()?;
    let MarkerKind::Ordered { n, delim, .. } = item.kind else {
        return None;
    };
    Some((item, n, delim))
}

fn step(of: &Prefix, item: &Marker, delim: Delim, expected: u32, line: usize, text: &str) -> Step {
    let sibling = parse_prefix(text);
    if sibling.quote.depth != of.quote.depth {
        return Step::End;
    }
    let Some(marker) = &sibling.marker else {
        if sibling.empty || sibling.content_column() > item.column {
            return Step::Skip;
        }
        return Step::End;
    };
    if marker.column > item.column {
        return Step::Skip;
    }
    let MarkerKind::Ordered {
        n: found,
        delim: found_delim,
        width,
    } = marker.kind
    else {
        return Step::End;
    };
    if marker.column < item.column || found_delim != delim || found != expected {
        return Step::End;
    }
    if found.checked_add(1).is_none_or(|v| v > MAX_ORDERED) {
        return Step::End;
    }
    Step::Take(Sibling {
        line,
        range: marker.symbol.start..marker.symbol.start + width,
        from: found,
        width,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
#[path = "renumber_tests.rs"]
mod tests;
