use std::collections::BTreeMap;
use std::ops::Range;

use rune_core::buffer::{Buffer, Edit};
use rune_md::continuation::{
    MAX_ORDERED, MarkerKind, Prefix, Run, Sibling, format_number, parse_prefix,
};

pub(super) struct Insertion {
    slot: usize,
    caret_line: usize,
    anchor_line: usize,
    anchor: Prefix,
    number: Range<usize>,
    base: u32,
    width: usize,
}

impl Insertion {
    pub(super) fn of(
        slot: usize,
        caret_line: usize,
        anchor_line: usize,
        anchor: Prefix,
        insert: &str,
        skip: usize,
    ) -> Option<Self> {
        let marker = parse_prefix(insert.get(skip..)?).marker?;
        let MarkerKind::Ordered { n, width, .. } = marker.kind else {
            return None;
        };
        let start = skip + marker.symbol.start;
        Some(Insertion {
            slot,
            caret_line,
            anchor_line,
            anchor,
            number: start..start + width,
            base: n,
            width,
        })
    }

    pub(super) fn slot(&self) -> usize {
        self.slot
    }

    pub(super) fn renumber(&self, insert: &mut String, shift: u32) {
        let number = self.base.saturating_add(shift).min(MAX_ORDERED);
        insert.replace_range(self.number.clone(), &format_number(number, self.width));
    }
}

pub(super) struct Claims {
    spans: Vec<Range<usize>>,
    reach: Vec<usize>,
}

impl Claims {
    pub(super) fn of<'a>(edits: impl IntoIterator<Item = &'a Edit>) -> Self {
        let mut spans: Vec<Range<usize>> = edits.into_iter().map(|e| e.start..e.end).collect();
        spans.sort_unstable_by_key(|span| span.start);
        let mut furthest = 0;
        let reach = spans
            .iter()
            .map(|span| {
                furthest = furthest.max(span.end);
                furthest
            })
            .collect();
        Claims { spans, reach }
    }

    fn overlaps(&self, range: &Range<usize>) -> bool {
        let starting_before_end = self.spans.partition_point(|span| span.start < range.end);
        starting_before_end
            .checked_sub(1)
            .and_then(|last| self.reach.get(last))
            .is_some_and(|&furthest| furthest > range.start)
    }
}

pub(super) struct Numbering {
    pub followers: Vec<Edit>,
    pub shifts: Vec<u32>,
}

struct Tally {
    run: Run,
    blocked: Vec<usize>,
    starts: Vec<usize>,
    ends: Vec<usize>,
}

impl Tally {
    fn scan(buf: &Buffer, claims: &Claims, insertion: &Insertion) -> Option<Self> {
        let first = insertion.caret_line + 1;
        let following = (first..buf.line_count()).map(|n| buf.line(n));
        let run = Run::scan(&insertion.anchor, first, following)?;
        let blocked = run
            .siblings()
            .iter()
            .enumerate()
            .filter(|(_, sibling)| {
                buf.line_start(sibling.line).is_none_or(|start| {
                    claims.overlaps(&(start + sibling.range.start..start + sibling.range.end))
                })
            })
            .map(|(index, _)| index)
            .collect();
        Some(Tally {
            run,
            blocked,
            starts: Vec::new(),
            ends: Vec::new(),
        })
    }

    fn add(&mut self, from: usize) {
        let cut = self
            .blocked
            .get(self.blocked.partition_point(|&index| index < from))
            .copied()
            .unwrap_or(self.run.siblings().len());
        if from < cut {
            self.starts.push(from);
            self.ends.push(cut);
        }
    }

    fn settle(mut self, numbers: &mut BTreeMap<usize, (Sibling, u32)>) {
        self.starts.sort_unstable();
        self.ends.sort_unstable();
        for (index, sibling) in self.run.siblings().iter().enumerate() {
            let opened = self.starts.partition_point(|&start| start <= index);
            let closed = self.ends.partition_point(|&end| end <= index);
            let Ok(shift) = u32::try_from(opened - closed) else {
                continue;
            };
            if shift == 0 {
                continue;
            }
            numbers
                .entry(sibling.line)
                .and_modify(|(_, total)| *total = total.saturating_add(shift))
                .or_insert_with(|| (sibling.clone(), shift));
        }
    }
}

pub(super) fn plan(buf: &Buffer, insertions: &[Insertion], claims: &Claims) -> Numbering {
    let mut numbers: BTreeMap<usize, (Sibling, u32)> = BTreeMap::new();
    let mut open: Vec<Tally> = Vec::new();
    let mut top_down: Vec<&Insertion> = insertions.iter().collect();
    top_down.sort_by_key(|insertion| insertion.caret_line);
    for insertion in top_down {
        let first = insertion.caret_line + 1;
        for tally in std::mem::take(&mut open) {
            if tally.run.ends_before(first) {
                tally.settle(&mut numbers);
            } else {
                open.push(tally);
            }
        }
        let served = open.iter_mut().find_map(|tally| {
            let from = tally.run.first_shifted_by(&insertion.anchor, first)?;
            Some((tally, from))
        });
        match served {
            Some((tally, from)) => tally.add(from),
            None => {
                if let Some(mut tally) = Tally::scan(buf, claims, insertion) {
                    tally.add(0);
                    open.push(tally);
                }
            }
        }
    }
    for tally in open {
        tally.settle(&mut numbers);
    }
    let mut earlier_on_line: BTreeMap<usize, u32> = BTreeMap::new();
    let shifts = insertions
        .iter()
        .map(|insertion| {
            let above = numbers
                .get(&insertion.anchor_line)
                .map_or(0, |(_, shift)| *shift);
            let siblings = earlier_on_line.entry(insertion.anchor_line).or_insert(0);
            let shift = above + *siblings;
            *siblings += 1;
            shift
        })
        .collect();
    let followers = numbers
        .into_iter()
        .filter_map(|(line, (sibling, shift))| {
            let start = buf.line_start(line)?;
            Some(Edit {
                start: start + sibling.range.start,
                end: start + sibling.range.end,
                insert: sibling.text_shifted_by(shift),
            })
        })
        .collect();
    Numbering { followers, shifts }
}
