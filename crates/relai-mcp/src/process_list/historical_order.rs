//! Compatibility for malformed timestamps in old on-disk rows. Date.parse
//! yields NaN, which the shipped runtime compares equal to every key. That
//! relation isn't transitive: neither a sentinel time nor a generic stable
//! sort preserves it. Only this case needs the same comparison *sequence*
//! (adaptive stable merge sorting as shipped in Node 26.8.2). Valid rosters
//! use relai-process-records' bounded heap, with no host sorting fallback.

type Key = Option<i64>;
struct History<'a> {
    keys: &'a [Key],
    threshold: usize,
}

pub(super) fn ordered(keys: &[Key]) -> Vec<u32> {
    let mut sort = History { keys, threshold: 7 };
    let mut order: Vec<_> = (0..keys.len() as u32).collect();
    let mut minimum = keys.len();
    let mut round = 0;
    while minimum >= 64 {
        round |= minimum & 1;
        minimum >>= 1;
    }
    let mut start = 0;
    let mut runs: Vec<(usize, usize)> = vec![];
    while start < order.len() {
        let n = sort.run(&mut order[start..], minimum + round);
        runs.push((start, n));
        start += n;
        sort.collapse(&mut order, &mut runs, false);
    }
    sort.collapse(&mut order, &mut runs, true);
    order
}

impl History<'_> {
    fn before(&self, x: u32, y: u32) -> bool {
        matches!((self.keys[x as usize],self.keys[y as usize]),(Some(a),Some(b)) if a>b)
    }

    fn run(&self, x: &mut [u32], minimum: usize) -> usize {
        if x.len() < 2 {
            return x.len();
        }
        let reverse = self.before(x[1], x[0]);
        let mut n = 2;
        while n < x.len() && self.before(x[n], x[n - 1]) == reverse {
            n += 1;
        }
        if reverse {
            x[..n].reverse();
        }
        while n < minimum.min(x.len()) {
            let mut lo = 0;
            let mut hi = n;
            while lo < hi {
                let mid = (lo + hi) / 2;
                if self.before(x[n], x[mid]) {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            x[lo..=n].rotate_right(1);
            n += 1;
        }
        n
    }

    fn collapse(&mut self, x: &mut [u32], runs: &mut Vec<(usize, usize)>, drain: bool) {
        while runs.len() > 1 {
            let mut i = runs.len() - 2;
            let short = |n: usize| n >= 2 && runs[n - 2].1 <= runs[n - 1].1 + runs[n].1;
            if drain || short(i) || short(i + 1) {
                if i > 0 && runs[i - 1].1 < runs[i + 1].1 {
                    i -= 1;
                }
            } else if runs[i].1 > runs[i + 1].1 {
                break;
            }
            let (start, a) = runs[i];
            let (_, b) = runs.remove(i + 1);
            runs[i].1 += b;
            self.merge(&mut x[start..start + a + b], a);
        }
    }

    fn merge(&mut self, x: &mut [u32], middle: usize) {
        // Exponential searches at the near edges skip rows already in place.
        let left = edge(&x[..middle], false, |k| !self.before(x[middle], k));
        if left == middle {
            return;
        }
        let right = middle + edge(&x[middle..], true, |k| self.before(k, x[middle - 1]));
        if right == middle {
            return;
        }
        let reverse = middle - left > right - middle;
        let part = x[left..right].to_vec();
        let (mut a, mut b) = part.split_at(middle - left);
        let mut out = &mut x[left..right];
        let done = |a: &[u32], b: &[u32]| {
            if reverse {
                a.is_empty() || b.len() <= 1
            } else {
                a.len() <= 1 || b.is_empty()
            }
        };
        let idx = |v: &[u32]| v[if reverse { v.len() - 1 } else { 0 }];
        let mut wins = [0usize; 2];
        let mut move_n = |from: &mut &[u32], n: usize| {
            let target = std::mem::take(&mut out);
            if reverse {
                let (rest, values) = from.split_at(from.len() - n);
                let (next, slot) = target.split_at_mut(target.len() - n);
                slot.copy_from_slice(values);
                *from = rest;
                out = next;
            } else {
                let (values, rest) = from.split_at(n);
                let (slot, next) = target.split_at_mut(n);
                slot.copy_from_slice(values);
                *from = rest;
                out = next;
            }
        };
        if reverse {
            move_n(&mut a, 1)
        } else {
            move_n(&mut b, 1)
        };
        'merge: while !done(a, b) {
            let choose_b = self.before(idx(b), idx(a)) != reverse;
            if choose_b {
                move_n(&mut b, 1);
            } else {
                move_n(&mut a, 1);
            }
            wins[usize::from(choose_b)] += 1;
            wins[usize::from(!choose_b)] = 0;
            if done(a, b) || wins[usize::from(choose_b)] < self.threshold {
                continue;
            }
            self.threshold += 1;
            loop {
                self.threshold = self.threshold.saturating_sub(1).max(1);
                let k = edge(a, reverse, |v| !self.before(idx(b), v));
                let n = if reverse { a.len() - k } else { k };
                move_n(&mut a, n);
                if done(a, b) {
                    break 'merge;
                }
                move_n(&mut b, 1);
                if done(a, b) {
                    break 'merge;
                }
                let k = edge(b, reverse, |v| self.before(v, idx(a)));
                let m = if reverse { b.len() - k } else { k };
                move_n(&mut b, m);
                if done(a, b) {
                    break 'merge;
                }
                move_n(&mut a, 1);
                if done(a, b) {
                    break 'merge;
                }
                if n < 7 && m < 7 {
                    break;
                }
            }
            self.threshold += 1;
            wins = [0, 0];
        }
        if reverse {
            let n = a.len();
            move_n(&mut a, n);
            let n = b.len();
            move_n(&mut b, n);
        } else {
            let n = b.len();
            move_n(&mut b, n);
            let n = a.len();
            move_n(&mut a, n);
        }
    }
}

fn edge(items: &[u32], from_end: bool, belongs: impl Fn(u32) -> bool) -> usize {
    let n = items.len();
    let (mut lo, mut hi) = (0, n);
    let mut d = 0;
    if from_end {
        while d < n && !belongs(items[n - d - 1]) {
            hi = n - d - 1;
            d = 2 * d + 1;
        }
        lo = n.saturating_sub(d);
    } else {
        while d < n && belongs(items[d]) {
            lo = d + 1;
            d = 2 * d + 1;
        }
        hi = d.min(n);
    }
    while lo < hi {
        let mid = (lo + hi) / 2;
        if belongs(items[mid]) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}
