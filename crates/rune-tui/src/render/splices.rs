use std::ops::Range;

// The matches the replace preview splices into one row, in byte order, each
// with the running change in the row's width once it and every splice before
// it are in place.
#[derive(Debug, Default)]
pub(super) struct Splices {
    ranges: Vec<Range<usize>>,
    shifts: Vec<isize>,
}

impl Splices {
    pub(super) fn push(&mut self, range: Range<usize>, shift: isize) {
        self.ranges.push(range);
        self.shifts.push(shift);
    }

    pub(super) fn shift_at(&self, byte: usize) -> isize {
        let done = self.ranges.partition_point(|range| range.end <= byte);
        done.checked_sub(1)
            .and_then(|i| self.shifts.get(i))
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn start_around(&self, byte: usize) -> Option<usize> {
        let next = self.ranges.partition_point(|range| range.end <= byte);
        let range = self.ranges.get(next)?;
        (range.start < byte).then_some(range.start)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_byte_takes_the_shift_of_every_splice_that_ends_at_or_before_it() {
        let mut splices = Splices::default();
        splices.push(2..4, 3);
        splices.push(6..9, -1);
        let shifts: Vec<isize> = (0..11).map(|byte| splices.shift_at(byte)).collect();
        assert_eq!(shifts, [0, 0, 0, 0, 3, 3, 3, 3, 3, -1, -1]);
    }

    #[test]
    fn only_a_byte_strictly_inside_a_splice_lies_around_its_start() {
        let mut splices = Splices::default();
        splices.push(2..4, 3);
        let around: Vec<Option<usize>> = (0..6).map(|byte| splices.start_around(byte)).collect();
        assert_eq!(around, [None, None, None, Some(2), None, None]);
    }

    #[test]
    fn no_splices_shift_nothing() {
        let splices = Splices::default();
        assert_eq!(splices.shift_at(usize::MAX), 0);
        assert_eq!(splices.start_around(usize::MAX), None);
    }
}
