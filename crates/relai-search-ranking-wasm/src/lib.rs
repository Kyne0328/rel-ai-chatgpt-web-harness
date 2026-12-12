//! Rank observed lexical Search result groups. This crate has no filesystem,
//! authorization, worker, process, or dependency on the application service.
#![cfg(any(test, target_arch = "wasm32", target_os = "linux"))]

use std::collections::BTreeSet;

const MAX_GROUPS: usize = 1000;
const MAX_PATTERN_BYTES: usize = 3000;
const MAX_LABEL_BYTES: usize = 131_072;
const OWNED: u32 = 1;
const IMPACTED: u32 = 2;
const PACKAGE: u32 = 4;

#[derive(Debug)]
struct Row {
    score: f64,
    matches: u32,
    ordinal: u32,
}

pub struct Ranking {
    tokens: Vec<String>,
    combined: String,
    expected: usize,
    rows: Vec<Row>,
}

fn search_tokens(pattern: &str) -> Vec<String> {
    // Split the same ASCII lower/digit-to-upper boundaries as the public
    // lexical search scorer before folding case and keeping ASCII tokens.
    let mut expanded = String::with_capacity(pattern.len());
    let mut previous = '\0';
    for character in pattern.chars() {
        if (previous.is_ascii_lowercase() || previous.is_ascii_digit())
            && character.is_ascii_uppercase()
        {
            expanded.push(' ');
        }
        expanded.push(character);
        previous = character;
    }
    let lower = expanded.to_lowercase();
    let mut seen = BTreeSet::new();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| token.len() >= 2 && seen.insert(*token))
        .map(str::to_owned)
        .collect()
}

impl Ranking {
    pub fn new(pattern: &str, expected: usize) -> Option<Self> {
        if pattern.len() > MAX_PATTERN_BYTES || expected == 0 || expected > MAX_GROUPS {
            return None;
        }
        let tokens = search_tokens(pattern);
        let combined = tokens.concat();
        Some(Self {
            tokens,
            combined,
            expected,
            rows: Vec::with_capacity(expected),
        })
    }

    pub fn offer(&mut self, path: &str, matches: u32, evidence: u32, graph_score: f64) -> bool {
        if self.rows.len() >= self.expected
            || path.is_empty()
            || path.len() > MAX_LABEL_BYTES
            || !(1..=MAX_GROUPS as u32).contains(&matches)
            || evidence & !(OWNED | IMPACTED | PACKAGE) != 0
        {
            return false;
        }
        let lower = path.to_lowercase();
        let collapsed: String = lower.chars().filter(char::is_ascii_alphanumeric).collect();
        let exact = if !self.combined.is_empty() && collapsed.contains(&self.combined) {
            1000
        } else {
            0
        };
        let token_hits = self
            .tokens
            .iter()
            .filter(|token| lower.contains(*token))
            .count() as i64;
        let depth = lower.bytes().filter(|b| *b == b'/').count() as i64;
        let base = exact + token_hits * 100 + i64::from(matches.min(20)) * 10 - depth;
        let mut boost = if graph_score.is_finite() {
            graph_score.clamp(0.0, 160.0)
        } else {
            0.0
        };
        if evidence & OWNED != 0 {
            boost += 180.0;
        }
        if evidence & IMPACTED != 0 {
            boost += 110.0;
        }
        if evidence & PACKAGE != 0 {
            boost += 50.0;
        }
        self.rows.push(Row {
            score: base as f64 + boost,
            matches,
            ordinal: self.rows.len() as u32,
        });
        true
    }

    pub fn finish(mut self) -> Option<Vec<u32>> {
        if self.rows.len() != self.expected {
            return None;
        }
        self.rows.sort_unstable_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .expect("finite rank score")
                .then_with(|| right.matches.cmp(&left.matches))
                .then_with(|| left.ordinal.cmp(&right.ordinal))
        });
        Some(self.rows.into_iter().map(|row| row.ordinal).collect())
    }
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
mod wasm {
    use super::{MAX_GROUPS, MAX_LABEL_BYTES, Ranking};
    use std::{cell::RefCell, ptr, slice, str};

    static mut INPUT: [u8; MAX_LABEL_BYTES] = [0; MAX_LABEL_BYTES];
    static mut POSITIONS: [u32; MAX_GROUPS] = [0; MAX_GROUPS];
    thread_local! { static ACTIVE: RefCell<Option<Ranking>> = const { RefCell::new(None) }; }

    // Each call consumes UTF-8 from a bounded scratch buffer. No Rust borrow
    // survives the call or depends on a pointer supplied by the host.
    fn with_input<T>(length: u32, read: impl FnOnce(&str) -> Option<T>) -> Option<T> {
        let length = length as usize;
        if length > MAX_LABEL_BYTES {
            return None;
        }
        // SAFETY: the non-shared, import-free memory cannot be changed by the
        // host during this synchronous call. This slice never escapes it.
        let bytes = unsafe { slice::from_raw_parts((&raw const INPUT).cast::<u8>(), length) };
        read(str::from_utf8(bytes).ok()?)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        1
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn input_ptr() -> u32 {
        (&raw mut INPUT).cast::<u8>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn positions_ptr() -> u32 {
        (&raw mut POSITIONS).cast::<u32>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn begin(pattern_length: u32, group_count: u32) -> i32 {
        ACTIVE.with_borrow_mut(|state| {
            if state.is_some() {
                return -1;
            }
            *state = with_input(pattern_length, |pattern| {
                Ranking::new(pattern, group_count as usize)
            });
            if state.is_some() { 0 } else { -1 }
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn offer(
        path_length: u32,
        matches: u32,
        evidence: u32,
        graph_score: f64,
    ) -> i32 {
        ACTIVE.with_borrow_mut(|state| {
            let ok = with_input(path_length, |path| {
                Some(state.as_mut()?.offer(path, matches, evidence, graph_score))
            }) == Some(true);
            if ok {
                0
            } else {
                *state = None;
                -1
            }
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn finish() -> i32 {
        ACTIVE.with_borrow_mut(|state| {
            let Some(positions) = state.take().and_then(Ranking::finish) else {
                return -1;
            };
            // SAFETY: positions is a distinct owned allocation of at most
            // MAX_GROUPS items. The output buffer is fixed and non-shared.
            unsafe {
                ptr::copy_nonoverlapping(
                    positions.as_ptr(),
                    (&raw mut POSITIONS).cast::<u32>(),
                    positions.len(),
                );
            }
            positions.len() as i32
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_path_match_density_and_ordinal_ties() {
        let mut ranker = Ranking::new("alphaThing alpha", 5).unwrap();
        assert_eq!(ranker.tokens, ["alpha", "thing"]);
        for (path, matches) in [
            ("src/more.js", 25),
            ("src/alpha-thing.js", 1),
            ("src/first.js", 24),
            ("src/second.js", 24),
            ("deep/src/lower.js", 25),
        ] {
            assert!(ranker.offer(path, matches, 0, 0.0));
        }
        assert_eq!(ranker.finish().unwrap(), [1, 0, 2, 3, 4]);
    }

    #[test]
    fn applies_only_bounded_hints_and_finite_graph_scores() {
        let mut ranker = Ranking::new("unrelated", 5).unwrap();
        for (path, flags, graph) in [
            ("a.js", 0, f64::INFINITY),
            ("b.js", 0, 500.0),
            ("c.js", OWNED, -8.0),
            ("d.js", IMPACTED | PACKAGE, 0.0),
            ("e.js", PACKAGE, 120.25),
        ] {
            assert!(ranker.offer(path, 1, flags, graph));
        }
        assert_eq!(ranker.finish().unwrap(), [2, 4, 1, 3, 0]);
    }

    #[test]
    fn refuses_bad_input_and_incomplete_receipts() {
        assert!(Ranking::new("", 0).is_none());
        assert!(Ranking::new("", MAX_GROUPS + 1).is_none());
        assert!(Ranking::new(&"x".repeat(MAX_PATTERN_BYTES + 1), 1).is_none());
        let mut ranker = Ranking::new("a", 2).unwrap();
        assert!(!ranker.offer("a", 0, 0, 0.0));
        assert!(!ranker.offer("a", 1, 8, 0.0));
        assert!(ranker.offer("a", 1, 0, 0.0));
        assert!(ranker.finish().is_none());
    }
}
