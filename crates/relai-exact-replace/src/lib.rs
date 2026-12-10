//! Literal occurrence/span selection within an already-admitted snapshot.
//! The caller owns subject validity, input/semantic limits, ambiguity policy,
//! path authority, textual replacement, and any filesystem effects.
#![forbid(unsafe_code)]

pub mod batch_preflight;

pub const MAX_FIRST_MATCHES: usize = 8;

mod sealed {
    pub trait Sealed {}
    impl Sealed for u8 {}
    impl Sealed for u16 {}
}

/// Closed set of storage units. Byte adapters report native byte offsets;
/// UTF-16 adapters preserve JavaScript indexing, including lone surrogates.
pub trait Unit: sealed::Sealed + Copy + Eq {}
impl Unit for u8 {}
impl Unit for u16 {}

pub type ByteMatcher = LiteralMatcher<u8>;
pub type Utf16Matcher = LiteralMatcher<u16>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchError {
    EmptyNeedle,
    InvalidOccurrence,
    Capacity,
    PositionOverflow,
}

/// Zero-based half-open range in the adapter's unchanged input units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub count: u64,
    pub selected: Option<Span>,
    first: [Span; MAX_FIRST_MATCHES],
    retained: usize,
}
impl Observation {
    /// Earliest matches in source order. The full count and selected
    /// occurrence are independent of this fixed-size prefix.
    pub fn first_matches(&self) -> &[Span] {
        &self.first[..self.retained]
    }
}

/// One streaming KMP scanner; the subject is never copied or retained.
/// Working memory is linear in the nonempty needle and independent of the
/// subject length and number of matches.
pub struct LiteralMatcher<U: Unit> {
    needle: Vec<U>,
    prefix: Vec<usize>,
    width: u64,
    occurrence: u64,
    processed: u64,
    matched: usize,
    output: Observation,
}

impl<U: Unit> LiteralMatcher<U> {
    pub fn new(needle: &[U], occurrence: u64) -> Result<Self, MatchError> {
        if needle.is_empty() {
            return Err(MatchError::EmptyNeedle);
        }
        if occurrence == 0 {
            return Err(MatchError::InvalidOccurrence);
        }
        let width = u64::try_from(needle.len()).map_err(|_| MatchError::PositionOverflow)?;
        let mut owned = Vec::new();
        let mut prefix = Vec::new();
        owned
            .try_reserve_exact(needle.len())
            .map_err(|_| MatchError::Capacity)?;
        prefix
            .try_reserve_exact(needle.len())
            .map_err(|_| MatchError::Capacity)?;
        owned.extend_from_slice(needle);
        prefix.resize(needle.len(), 0);
        let mut matched = 0;
        for at in 1..needle.len() {
            matched = advance(needle, &prefix, matched, needle[at]);
            prefix[at] = matched;
        }
        Ok(Self {
            needle: owned,
            prefix,
            width,
            occurrence,
            processed: 0,
            matched: 0,
            output: Observation {
                count: 0,
                selected: None,
                first: [Span::default(); MAX_FIRST_MATCHES],
                retained: 0,
            },
        })
    }

    pub fn units_processed(&self) -> u64 {
        self.processed
    }

    /// Feed the next contiguous chunk in source order. Empty chunks are
    /// harmless. Overflow rejects before consuming any unit of this chunk.
    pub fn feed(&mut self, chunk: &[U]) -> Result<(), MatchError> {
        let width = u64::try_from(chunk.len()).map_err(|_| MatchError::PositionOverflow)?;
        let end = self
            .processed
            .checked_add(width)
            .ok_or(MatchError::PositionOverflow)?;
        for &unit in chunk {
            self.processed += 1;
            self.matched = advance(&self.needle, &self.prefix, self.matched, unit);
            if self.matched == self.needle.len() {
                let span = Span {
                    start: self.processed - self.width,
                    end: self.processed,
                };
                // A nonoverlapping match consumes at least one position, so
                // the count is bounded by the prechecked processed length.
                self.output.count += 1;
                if self.output.count == self.occurrence {
                    self.output.selected = Some(span);
                }
                if self.output.retained < MAX_FIRST_MATCHES {
                    self.output.first[self.output.retained] = span;
                    self.output.retained += 1;
                }
                // Discard any overlapping fallback after a full match, as
                // stock resumes indexOf at the end of the preceding match.
                self.matched = 0;
            }
        }
        debug_assert_eq!(self.processed, end);
        Ok(())
    }

    pub fn finish(self) -> Observation {
        self.output
    }
}

fn advance<U: Unit>(needle: &[U], prefix: &[usize], mut matched: usize, unit: U) -> usize {
    while matched > 0 && needle[matched] != unit {
        matched = prefix[matched - 1];
    }
    matched + usize::from(needle[matched] == unit)
}

/// Convenience for an already-borrowed native slice, with the same scanner
/// and semantics as the streaming adapter.
pub fn find_exact<U: Unit>(
    needle: &[U],
    subject: &[U],
    occurrence: u64,
) -> Result<Observation, MatchError> {
    let mut matcher = LiteralMatcher::new(needle, occurrence)?;
    matcher.feed(subject)?;
    Ok(matcher.finish())
}

#[cfg(test)]
mod tests;
