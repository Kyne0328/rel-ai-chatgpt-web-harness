//! Portable ranking for a single, already-authorized in-process observation.
//! Unlike the detached projection, this synchronous scan needs no freshness,
//! identity or grant envelope. Its positions never identify OS processes.
use crate::{Phase, Selection};
use alloc::{collections::BinaryHeap, vec::Vec};
use core::cmp::Reverse;

#[derive(Clone, Copy)]
pub struct StockSelection {
    selection: Selection,
    impossible_phase: bool,
}

impl StockSelection {
    pub fn new(
        phase: Option<Phase>,
        impossible_phase: bool,
        include_terminal: bool,
        terminal_only: bool,
        limit: f64,
    ) -> Self {
        Self {
            selection: Selection {
                phase,
                include_terminal,
                terminal_only,
                limit: limit.is_finite().then_some(limit as usize),
            },
            impossible_phase,
        }
    }

    pub fn admits(self, phase: Phase) -> bool {
        !self.impossible_phase && self.selection.admits(phase)
    }

    pub fn page_limit(self) -> usize {
        self.selection.page_limit()
    }
}

// Later time first; earliest observer position wins a tie. Keeping only the
// best k entries bounds memory without cutting the authorized roster early.
type Rank = Reverse<(i64, Reverse<u32>)>;

pub struct StockList {
    select: StockSelection,
    newest: BinaryHeap<Rank>,
    unknown_order_stamp: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum StockOrder {
    Ranked(Vec<u32>),
    // The original host treated a NaN comparator as equal, even between
    // unrelated timestamps. Do not invent an order or drop such a record.
    HostCompatibility,
}

impl StockList {
    pub fn new(select: StockSelection) -> Self {
        Self {
            select,
            newest: BinaryHeap::with_capacity(select.page_limit()),
            unknown_order_stamp: false,
        }
    }

    pub fn observe(&mut self, position: u32, phase: Phase, started: f64, ended: Option<f64>) {
        if !self.select.admits(phase) {
            return;
        }
        let stamp = self.select.selection.order_stamp(started, ended);
        if !(-8_640_000_000_000_000.0..=8_640_000_000_000_000.0).contains(&stamp)
            || stamp != stamp as i64 as f64
        {
            self.unknown_order_stamp = true;
            return;
        }
        let rank = Reverse((stamp as i64, Reverse(position)));
        if self.newest.len() < self.select.page_limit() {
            self.newest.push(rank);
        } else if let Some(mut worst) = self.newest.peek_mut()
            && rank < *worst
        {
            *worst = rank;
        }
    }

    pub fn finish(self) -> StockOrder {
        if self.unknown_order_stamp {
            return StockOrder::HostCompatibility;
        }
        StockOrder::Ranked(
            self.newest
                .into_sorted_vec()
                .into_iter()
                .map(|Reverse((_, Reverse(position)))| position)
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn complete_roster_before_cap_and_stable_ties() {
        let select = StockSelection::new(None, false, false, false, 2.8);
        let mut scan = StockList::new(select);
        scan.observe(0, Phase::Exited, 900.0, None);
        scan.observe(1, Phase::Running, 3.0, None);
        scan.observe(2, Phase::Orphaned, 3.0, None);
        scan.observe(3, Phase::Starting, 4.0, None);
        scan.observe(4, Phase::Stopping, 3.0, None);
        assert_eq!(scan.finish(), StockOrder::Ranked(vec![3, 1]));
    }

    #[test]
    fn terminal_history_and_invalid_stamp_without_dropping_known_rows() {
        let select = StockSelection::new(None, false, false, true, f64::NAN);
        let mut scan = StockList::new(select);
        scan.observe(0, Phase::Orphaned, f64::NAN, None);
        scan.observe(1, Phase::Stopped, 1.0, Some(4.0));
        scan.observe(2, Phase::Exited, 2.0, None);
        scan.observe(3, Phase::Failed, f64::NAN, Some(3.0));
        assert_eq!(scan.finish(), StockOrder::Ranked(vec![1, 3, 2]));
        let mut scan = StockList::new(select);
        scan.observe(0, Phase::Stopped, 1.0, Some(f64::NAN));
        assert_eq!(scan.finish(), StockOrder::HostCompatibility);

        let mut scan = StockList::new(StockSelection::new(
            Some(Phase::Running),
            true,
            false,
            false,
            1.0,
        ));
        scan.observe(0, Phase::Running, f64::NAN, None);
        assert_eq!(scan.finish(), StockOrder::Ranked(vec![]));
    }
}
