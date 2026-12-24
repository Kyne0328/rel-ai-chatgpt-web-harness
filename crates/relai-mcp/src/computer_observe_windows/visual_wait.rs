//! The normal Computer observation key includes the unscaled PNG and its
//! input mapping. Fresh capture metadata must not itself count as a change.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::time::Duration;

pub(super) const INVALID: &str = "INVALID_TOOL_ARGUMENTS";

pub(super) fn image_key(
    png: &[u8],
    window_id: &str,
    process_id: u32,
    process_started_at: &str,
    display_id: &str,
    mapping: (i32, i32, i32, i32),
) -> Result<String, &'static str> {
    let (x, y, width, height) = mapping;
    let material = serde_json::to_vec(&(
        format!("{:x}", Sha256::digest(png)),
        window_id,
        process_id,
        process_started_at,
        display_id,
        x,
        y,
        width,
        height,
    ))
    .map_err(|_| INVALID)?;
    Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(material)))
}

pub(super) enum Wait<'a> {
    Change { previous: Option<&'a str> },
    Stable { stable_ms: u64 },
}

pub(super) struct Plan<'a> {
    timeout: Duration,
    poll: Duration,
    stable: Option<Duration>,
    baseline: Option<&'a str>,
}

impl<'a> Plan<'a> {
    pub(super) fn new(timeout_ms: u64, poll_ms: u64, mode: Wait<'a>) -> Result<Self, &'static str> {
        if !(100..=30_000).contains(&timeout_ms) || !(50..=1_000).contains(&poll_ms) {
            return Err(INVALID);
        }
        let (stable, baseline) = match mode {
            Wait::Change { previous } => {
                if let Some(key) = previous {
                    if key.len() != 43 || !URL_SAFE_NO_PAD.decode(key).is_ok_and(|d| d.len() == 32)
                    {
                        return Err(INVALID);
                    }
                }
                (None, previous)
            }
            Wait::Stable { stable_ms } if (100..=5_000).contains(&stable_ms) => {
                (Some(Duration::from_millis(stable_ms.min(timeout_ms))), None)
            }
            _ => return Err(INVALID),
        };
        Ok(Self {
            timeout: Duration::from_millis(timeout_ms),
            poll: Duration::from_millis(poll_ms),
            stable,
            baseline,
        })
    }

    /// An opaque baseline can come only from an existing owner-held observation
    /// after its session, app and display checks; an unbound ID is not a key.
    /// The first new baseline capture precedes the poll clock, as on the host.
    pub(super) fn run<T>(
        self,
        mut sample: impl FnMut() -> Result<(String, T), &'static str>,
        mut sleep: impl FnMut(Duration) -> Result<(), &'static str>,
        now: impl Fn() -> Duration,
    ) -> Result<(T, u64, Option<u64>), &'static str> {
        let mut last = match self.baseline {
            Some(value) => value.to_owned(),
            None => sample()?.0,
        };
        let started = now();
        let mut same_since = started;
        loop {
            let current = now();
            let elapsed = current.saturating_sub(started);
            if elapsed >= self.timeout {
                return Err(if self.stable.is_some() {
                    "COMPUTER_WAIT_FOR_STABLE_TIMEOUT"
                } else {
                    "COMPUTER_WAIT_FOR_CHANGE_TIMEOUT"
                });
            }
            let mut delay = (self.timeout - elapsed).min(self.poll);
            if let Some(stable) = self.stable {
                delay = delay.min(stable.saturating_sub(current.saturating_sub(same_since)));
            }
            if !delay.is_zero() {
                sleep(delay)?;
            }
            let (key, frame) = sample()?;
            let sampled = now();
            let complete = match self.stable {
                Some(stable) if key == last => sampled.saturating_sub(same_since) >= stable,
                Some(_) => {
                    same_since = sampled;
                    last = key;
                    false
                }
                None => key != last,
            };
            // The last poll may end at the deadline. Only a fresh, verified
            // frame is returned; the caller also enforces the outer Job deadline.
            if complete {
                let duration_ms =
                    (sampled.saturating_sub(started).as_secs_f64() * 1000.0).round() as u64;
                return Ok((
                    frame,
                    duration_ms,
                    self.stable.map(|d| d.as_millis() as u64),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn exact_host_digest_and_geometry_are_part_of_the_baseline() {
        let key = |x| {
            image_key(
                b"synthetic fixture",
                "988",
                42,
                "638128437512345679",
                r"\\.\DISPLAY1",
                (x, 30, 320, 80),
            )
            .unwrap()
        };
        // Reference value from computerManager.ts appImageSha256 with principalFingerprint.
        assert_eq!(key(-1), "DemLhg1QrqYt7q9aNPc5hJVkAOH9bFcz6Z-BOsdLsCk");
        assert_ne!(key(-1), key(0));
    }

    #[test]
    fn fresh_change_stability_timeout_and_cancellation() {
        let plan = |mode| Plan::new(250, 75, mode).unwrap();
        let time = Cell::new(Duration::ZERO);
        let clock = || time.get();
        let sleep = |d: Duration| {
            time.set(time.get() + d);
            Ok(())
        };
        let previous = URL_SAFE_NO_PAD.encode([1; 32]);
        let mut frames = [previous.clone(), "new".into()].into_iter();
        let run = plan(Wait::Change {
            previous: Some(&previous),
        })
        .run(|| Ok((frames.next().unwrap(), "changed")), sleep, clock)
        .unwrap();
        assert_eq!(run, ("changed", 150, None));
        let mut frames = ["a", "b", "b", "b"].into_iter().enumerate();
        let run = plan(Wait::Stable { stable_ms: 100 })
            .run(
                || {
                    let (index, key) = frames.next().unwrap();
                    Ok((key.to_owned(), index))
                },
                sleep,
                clock,
            )
            .unwrap();
        assert_eq!(run, (3, 175, Some(100)));
        let run = plan(Wait::Stable { stable_ms: 500 })
            .run(|| Ok(("same".into(), ())), sleep, clock)
            .unwrap();
        assert_eq!(run, ((), 250, Some(250)));
        let run =
            plan(Wait::Change { previous: None }).run(|| Ok(("same".into(), ())), sleep, clock);
        assert_eq!(run, Err("COMPUTER_WAIT_FOR_CHANGE_TIMEOUT"));
        let run = plan(Wait::Stable { stable_ms: 100 }).run(
            || Ok(("same".into(), ())),
            |_| Err("CANCELLED"),
            clock,
        );
        assert_eq!(run, Err("CANCELLED"));
        let run = plan(Wait::Change { previous: None }).run(
            || Err::<(String, ()), _>("APP_TARGET_STALE"),
            sleep,
            clock,
        );
        assert_eq!(run, Err("APP_TARGET_STALE"));
    }

    #[test]
    fn reject_invalid_or_unbound_input_before_capture() {
        let mode = || Wait::Change { previous: None };
        assert!(Plan::new(99, 100, mode()).is_err());
        assert!(Plan::new(30_001, 100, mode()).is_err());
        assert!(Plan::new(100, 49, mode()).is_err());
        assert!(Plan::new(100, 1_001, mode()).is_err());
        assert!(Plan::new(100, 100, Wait::Stable { stable_ms: 99 }).is_err());
        assert!(
            Plan::new(
                100,
                100,
                Wait::Change {
                    previous: Some("obs_user_id")
                }
            )
            .is_err()
        );
    }
}
