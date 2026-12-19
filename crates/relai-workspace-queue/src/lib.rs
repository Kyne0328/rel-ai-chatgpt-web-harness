//! FIFO admission, independent of transport, project paths and user identities.
use std::collections::{BTreeMap, VecDeque};

const MAX_REQUESTS: usize = 65_536;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Read,
    Write,
}

struct Waiting {
    ticket: i32,
    mode: Mode,
    deadline: f64,
}

#[derive(Default)]
struct Lane {
    wait: VecDeque<Waiting>,
    held: BTreeMap<i32, Mode>,
    writer: i32,
}

#[derive(Default)]
pub struct Queue {
    lanes: BTreeMap<i32, Lane>,
    count: usize,
}

impl Queue {
    pub fn enqueue(&mut self, lane: i32, ticket: i32, mode: Mode, deadline: f64) -> bool {
        if lane <= 0 || ticket <= 0 || self.count >= MAX_REQUESTS {
            return false;
        }
        let lane = self.lanes.entry(lane).or_default();
        if lane.held.contains_key(&ticket) || lane.wait.iter().any(|r| r.ticket == ticket) {
            return false;
        }
        lane.wait.push_back(Waiting {
            ticket,
            mode,
            deadline,
        });
        self.count += 1;
        true
    }

    fn trim(&mut self, key: i32) {
        if self
            .lanes
            .get(&key)
            .is_some_and(|l| l.held.is_empty() && l.wait.is_empty())
        {
            self.lanes.remove(&key);
        }
    }

    /// Cancellation/timeouts from the host apply only to a still queued turn.
    /// Never recycle a held turn merely because its waiter was cancelled.
    pub fn remove(&mut self, key: i32, ticket: i32) -> bool {
        let Some(lane) = self.lanes.get_mut(&key) else {
            return false;
        };
        let Some(index) = lane.wait.iter().position(|r| r.ticket == ticket) else {
            return false;
        };
        lane.wait.remove(index);
        self.count -= 1;
        self.trim(key);
        true
    }

    /// One transition at a time: a positive ticket was admitted, a negative
    /// ticket expired, zero means the head is blocked or no turn is waiting.
    pub fn advance(&mut self, key: i32, now: f64) -> i32 {
        let Some(lane) = self.lanes.get_mut(&key) else {
            return 0;
        };
        let Some(head) = lane.wait.front() else {
            return 0;
        };
        if head.deadline > 0.0 && now >= head.deadline {
            let expired = lane.wait.pop_front().expect("head still present").ticket;
            self.count -= 1;
            self.trim(key);
            return -expired;
        }
        if lane.writer != 0 || (head.mode == Mode::Write && !lane.held.is_empty()) {
            return 0;
        }
        let next = lane.wait.pop_front().expect("head still present");
        if next.mode == Mode::Write {
            lane.writer = next.ticket;
        }
        lane.held.insert(next.ticket, next.mode);
        next.ticket
    }

    pub fn release(&mut self, key: i32, ticket: i32) -> bool {
        let Some(lane) = self.lanes.get_mut(&key) else {
            return false;
        };
        let Some(mode) = lane.held.remove(&ticket) else {
            return false;
        };
        if mode == Mode::Write {
            lane.writer = 0;
        }
        self.count -= 1;
        self.trim(key);
        true
    }

    pub fn pending(&self, key: i32) -> usize {
        self.lanes.get(&key).map_or(0, |l| l.wait.len())
    }

    pub fn waiting(&self, key: i32, index: usize) -> i32 {
        self.lanes
            .get(&key)
            .and_then(|l| l.wait.get(index))
            .map_or(0, |e| e.ticket)
    }

    pub fn writer(&self, key: i32) -> i32 {
        self.lanes.get(&key).map_or(0, |l| l.writer)
    }

    pub fn readers(&self, key: i32) -> usize {
        self.lanes
            .get(&key)
            .map_or(0, |l| if l.writer == 0 { l.held.len() } else { 0 })
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::*;
    // One instantiated, private module per service. No imported effects.
    static OWNER: std::sync::Mutex<Queue> = std::sync::Mutex::new(Queue {
        lanes: BTreeMap::new(),
        count: 0,
    });

    #[unsafe(no_mangle)]
    extern "C" fn abi_version() -> i32 {
        1
    }
    #[unsafe(no_mangle)]
    extern "C" fn enqueue(key: i32, ticket: i32, writer: i32, deadline: f64) -> i32 {
        let mode = if writer == 0 { Mode::Read } else { Mode::Write };
        OWNER.lock().unwrap().enqueue(key, ticket, mode, deadline) as i32
    }
    #[unsafe(no_mangle)]
    extern "C" fn remove(key: i32, ticket: i32) -> i32 {
        OWNER.lock().unwrap().remove(key, ticket) as i32
    }
    #[unsafe(no_mangle)]
    extern "C" fn advance(key: i32, now: f64) -> i32 {
        OWNER.lock().unwrap().advance(key, now)
    }
    #[unsafe(no_mangle)]
    extern "C" fn release(key: i32, ticket: i32) -> i32 {
        OWNER.lock().unwrap().release(key, ticket) as i32
    }
    #[unsafe(no_mangle)]
    extern "C" fn pending(key: i32) -> usize {
        OWNER.lock().unwrap().pending(key)
    }
    #[unsafe(no_mangle)]
    extern "C" fn waiting(key: i32, index: usize) -> i32 {
        OWNER.lock().unwrap().waiting(key, index)
    }
    #[unsafe(no_mangle)]
    extern "C" fn writer(key: i32) -> i32 {
        OWNER.lock().unwrap().writer(key)
    }
    #[unsafe(no_mangle)]
    extern "C" fn readers(key: i32) -> usize {
        OWNER.lock().unwrap().readers(key)
    }
}
