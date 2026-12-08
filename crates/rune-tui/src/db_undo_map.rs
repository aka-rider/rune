#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UndoMap {
    offset: i64,
    floor: i64,
    ceiling: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TokenNumbering {
    FromBridge,
    Seeded { lineage_len: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BindOutcome {
    pub(crate) local_pos: i64,
    pub(crate) numbering: TokenNumbering,
    pub(crate) bridged: bool,
    pub(crate) replayed: i64,
}

impl UndoMap {
    pub(crate) const IDENTITY: UndoMap = UndoMap {
        offset: 0,
        floor: 0,
        ceiling: None,
    };

    pub(crate) fn of_bind(outcome: BindOutcome) -> UndoMap {
        let bridged = i64::from(outcome.bridged);
        let (seeded, ceiling) = match outcome.numbering {
            TokenNumbering::Seeded { lineage_len } => (lineage_len, None),
            TokenNumbering::FromBridge => (0, Some(bridged)),
        };
        UndoMap {
            offset: outcome.local_pos - outcome.replayed - bridged - seeded,
            floor: bridged,
            ceiling,
        }
    }

    pub(crate) fn of_rebase(local_pos: i64) -> UndoMap {
        UndoMap {
            offset: local_pos - 1,
            floor: 1,
            ceiling: Some(1),
        }
    }

    pub(crate) fn resolve(self, local_pos: i64) -> Option<i64> {
        let resolved = local_pos - self.offset;
        let in_range = resolved >= self.floor && self.ceiling.is_none_or(|c| resolved <= c);
        in_range.then_some(resolved)
    }

    pub(crate) fn redo_tail_truncated(&mut self) {
        self.ceiling = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(numbering: TokenNumbering, bridged: bool, replayed: i64) -> UndoMap {
        UndoMap::of_bind(BindOutcome {
            local_pos: 2,
            numbering,
            bridged,
            replayed,
        })
    }

    #[test]
    fn a_bind_that_sent_nothing_cannot_name_a_position_past_the_one_it_bound_at() {
        let map = bind(TokenNumbering::FromBridge, false, 0);

        assert_eq!(map.resolve(2), Some(0));
        assert_eq!(map.resolve(3), None);
    }

    #[test]
    fn a_bind_that_sent_a_bridge_cannot_name_a_position_below_it_or_past_it() {
        let map = bind(TokenNumbering::FromBridge, true, 0);

        assert_eq!(map.resolve(2), Some(1));
        assert_eq!(map.resolve(1), None);
        assert_eq!(map.resolve(3), None);
    }

    #[test]
    fn a_seeded_bind_names_every_position_of_its_lineage() {
        let map = bind(TokenNumbering::Seeded { lineage_len: 2 }, false, 0);

        assert_eq!(map.resolve(0), Some(0));
        assert_eq!(map.resolve(5), Some(5));
    }

    #[test]
    fn a_truncated_redo_tail_lifts_the_ceiling() {
        let mut map = bind(TokenNumbering::FromBridge, true, 0);
        map.redo_tail_truncated();

        assert_eq!(map.resolve(9), Some(8));
    }
}
