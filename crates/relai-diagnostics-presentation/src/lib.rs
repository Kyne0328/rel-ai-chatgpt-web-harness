//! First-occurrence selection for already-normalized diagnostics display rows.
//!
//! The caller retains the originals, provides a deterministic fingerprint of
//! the exact joined UTF-16 code units, and supplies requested verification
//! slices. A fingerprint is only a lookup hint; equality is checked here.
#![forbid(unsafe_code)]

pub mod mutation_health;
pub mod validation;

use std::collections::BTreeMap;

pub const MAX_RESULTS: usize = 5_000;
pub const MAX_COMPARE_UNITS: usize = 2_048;

/// The joined legacy key has four literal colons, including between empty
/// fields. Numeric fields arrive as the host's exact JavaScript String values.
pub fn joined_key_units<'a>(fields: [&'a [u16]; 5]) -> impl Iterator<Item = u16> + 'a {
    fields.into_iter().enumerate().flat_map(|(index, units)| {
        (index != 0)
            .then_some(u16::from(b':'))
            .into_iter()
            .chain(units.iter().copied())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeyHint {
    /// Hint over the exact joined UTF-16LE stream. Equal keys must receive
    /// the same hint; distinct keys are allowed to share it.
    pub fingerprint: [u8; 32],
    /// Total code units, not bytes, Unicode scalars, or a truncated prefix.
    pub units: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Compare {
    /// Earlier selected and newly observed source ordinals; zero-based.
    pub earlier: u32,
    pub incoming: u32,
    /// Range inside the joined key streams, in UTF-16 code units.
    pub offset: u64,
    pub units: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Compare(Compare),
    Selected(u32),
    Duplicate {
        incoming: u32,
        earlier: u32,
    },
    /// The first unique prefix already fills the result cap. The host can
    /// supply its original total to finish without sending more row keys.
    Full,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Projection {
    pub positions: Vec<u32>,
    pub diagnostic_count: u32,
    /// Duplicate-only omissions also count as truncation in the public API.
    pub truncated: bool,
}

#[derive(Clone, Copy)]
struct Pending {
    hint: KeyHint,
    candidate: usize,
    offset: u64,
}

pub struct Selector {
    limit: usize,
    admitted: u32,
    positions: Vec<u32>,
    buckets: BTreeMap<KeyHint, Vec<u32>>,
    pending: Option<Pending>,
}

impl Selector {
    pub fn new(limit: usize) -> Option<Self> {
        (1..=MAX_RESULTS).contains(&limit).then(|| Self {
            limit,
            admitted: 0,
            positions: Vec::new(),
            buckets: BTreeMap::new(),
            pending: None,
        })
    }

    /// Offer one row in original order. While verification is pending, a
    /// second offer is invalid and cannot advance or modify this selector.
    pub fn offer(&mut self, hint: KeyHint) -> Option<Decision> {
        if self.pending.is_some() {
            return None;
        }
        if self.positions.len() == self.limit {
            return Some(Decision::Full);
        }
        if hint.units < 4 || self.admitted == u32::MAX {
            return None;
        }
        if self.buckets.contains_key(&hint) {
            self.pending = Some(Pending {
                hint,
                candidate: 0,
                offset: 0,
            });
            return self.comparison().map(Decision::Compare);
        }
        Some(self.select(hint))
    }

    /// Provide both exact UTF-16 spans for the current comparison. Stale
    /// offsets/ordinals or a short span are rejected without changing state.
    pub fn compare(
        &mut self,
        request: Compare,
        earlier: &[u16],
        incoming: &[u16],
    ) -> Option<Decision> {
        if self.comparison()? != request
            || earlier.len() != request.units as usize
            || incoming.len() != request.units as usize
        {
            return None;
        }
        let mut pending = self.pending?;
        if earlier == incoming {
            // The requested range was bounded by the remaining key units.
            pending.offset += u64::from(request.units);
            if pending.offset == pending.hint.units {
                self.pending = None;
                self.admitted += 1;
                return Some(Decision::Duplicate {
                    incoming: request.incoming,
                    earlier: request.earlier,
                });
            }
        } else {
            // A hash match, even across several equal slices, does not imply
            // equality. Check any remaining selected keys in that bucket.
            pending.candidate += 1;
            pending.offset = 0;
            if self.buckets[&pending.hint].len() == pending.candidate {
                self.pending = None;
                return Some(self.select(pending.hint));
            }
        }
        self.pending = Some(pending);
        self.comparison().map(Decision::Compare)
    }

    /// Finish using the independent host observation of the pre-dedup count.
    /// Below the cap, all rows must have been offered and settled. Only a
    /// filled cap permits a larger original count without further selection.
    pub fn finish(self, diagnostic_count: u32) -> Option<Projection> {
        if self.pending.is_some()
            || diagnostic_count < self.admitted
            || (diagnostic_count != self.admitted && self.positions.len() != self.limit)
        {
            return None;
        }
        let truncated = diagnostic_count as usize > self.positions.len();
        Some(Projection {
            positions: self.positions,
            diagnostic_count,
            truncated,
        })
    }

    fn comparison(&self) -> Option<Compare> {
        let pending = self.pending?;
        Some(Compare {
            earlier: *self.buckets.get(&pending.hint)?.get(pending.candidate)?,
            incoming: self.admitted,
            offset: pending.offset,
            units: (pending.hint.units - pending.offset).min(MAX_COMPARE_UNITS as u64) as u32,
        })
    }

    fn select(&mut self, hint: KeyHint) -> Decision {
        let ordinal = self.admitted;
        self.positions.push(ordinal);
        self.buckets.entry(hint).or_default().push(ordinal);
        self.admitted += 1;
        Decision::Selected(ordinal)
    }
}

#[cfg(test)]
mod tests;
