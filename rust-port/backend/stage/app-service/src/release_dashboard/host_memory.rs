//! Read-only Linux physical memory for the existing authorized Troubleshooting
//! view. The only input is this kernel namespace's fixed procfs meminfo file.
//! No user-selected resource, process data, active policy or export capability.
use super::diagnostics::UNCHECKED_MESSAGE;
use rustix::fs::{self, FileType, Mode, OFlags, ResolveFlags};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Read,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;

const CAP: usize = 16 * 1024;
const INTERVAL: Duration = Duration::from_secs(5);
const STALE_AFTER: Duration = Duration::from_secs(15);
const WAIT: Duration = Duration::from_millis(600);
const MAX_WIRE_INTEGER: u64 = (1 << 53) - 1;
const COLLECTED_NOTE: &str = "Linux physical memory was sampled for display. Service logs and failed activity were not collected by this report.";
const VIEW_SCOPE: &str =
    "Linux kernel memory view, not a process or container limit. Paging rates were not measured.";

#[derive(Debug, Eq, PartialEq)]
struct Memory {
    total: u64,
    available: u64,
    commit_used: Option<u64>,
    commit_limit: Option<u64>,
}

impl Memory {
    fn parse(data: &[u8]) -> Option<Self> {
        if data.is_empty() || data.len() > CAP || !data.is_ascii() || !data.ends_with(b"\n") {
            return None;
        }
        let (mut total, mut available, mut commit_used, mut commit_limit) =
            (None, None, None, None);
        for row in std::str::from_utf8(data).ok()?.lines() {
            let Some((key, value)) = row.split_once(':') else {
                continue;
            };
            let target = match key {
                "MemTotal" => &mut total,
                "MemAvailable" => &mut available,
                "Committed_AS" => &mut commit_used,
                "CommitLimit" => &mut commit_limit,
                _ => continue,
            };
            let mut tokens = value.split_ascii_whitespace();
            let decimal = tokens.next()?;
            if target.is_some()
                || !decimal.bytes().all(|b| b.is_ascii_digit())
                || tokens.next() != Some("kB")
                || tokens.next().is_some()
            {
                return None;
            }
            let bytes = decimal.parse::<u64>().ok()?.checked_mul(1024)?;
            if bytes > MAX_WIRE_INTEGER {
                return None;
            }
            *target = Some(bytes);
        }
        let (total, available) = (total?, available?);
        (total > 0 && available <= total).then_some(Self {
            total,
            available,
            commit_used,
            commit_limit: commit_limit.filter(|n| *n != 0),
        })
    }
}

fn fixed_kernel_memory() -> Option<Memory> {
    let proc = fs::open(
        "/proc",
        OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    if fs::fstatfs(&proc).ok()?.f_type != fs::PROC_SUPER_MAGIC {
        return None;
    }
    let resolve = ResolveFlags::BENEATH
        | ResolveFlags::NO_XDEV
        | ResolveFlags::NO_SYMLINKS
        | ResolveFlags::NO_MAGICLINKS;
    let open = |flags| {
        fs::openat2(
            &proc,
            "meminfo",
            flags | OFlags::CLOEXEC,
            Mode::empty(),
            resolve,
        )
        .ok()
    };
    // Pin and check before opening bytes. Do not follow a replaced, symlinked,
    // bind-mounted, magic-link or non-procfs imitation of this kernel entry.
    let pin = open(OFlags::PATH)?;
    let before = fs::fstat(&pin).ok()?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
        return None;
    }
    let input = open(OFlags::RDONLY | OFlags::NONBLOCK)?;
    let after = fs::fstat(&input).ok()?;
    if (before.st_dev, before.st_ino, before.st_mode) != (after.st_dev, after.st_ino, after.st_mode)
        || fs::fstatfs(&input).ok()?.f_type != fs::PROC_SUPER_MAGIC
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(4096);
    File::from(input)
        .take((CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Memory::parse(&bytes)
}

struct Sample {
    memory: Memory,
    sampled_at_ms: u64,
    clock: Instant,
}

impl Sample {
    fn take() -> Option<Self> {
        let memory = fixed_kernel_memory()?;
        let sampled_at_ms = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis(),
        )
        .ok()?;
        (sampled_at_ms <= MAX_WIRE_INTEGER).then_some(Self {
            memory,
            sampled_at_ms,
            clock: Instant::now(),
        })
    }

    fn pressure(&self, now: Instant) -> Option<Value> {
        let age = now.saturating_duration_since(self.clock);
        if age > STALE_AFTER {
            return None;
        }
        let available_commit = self
            .memory
            .commit_limit
            .zip(self.memory.commit_used)
            .map(|(limit, used)| limit.saturating_sub(used));
        Some(json!({
            "physicalTotalBytes": self.memory.total,
            "physicalAvailableBytes": self.memory.available,
            "physicalAvailableKind":"available",
            "commitUsedBytes": self.memory.commit_used,
            "commitLimitBytes": self.memory.commit_limit,
            "commitAvailableBytes": available_commit,
            "source":"linux-proc-meminfo",
            "sampledAtMs":self.sampled_at_ms,
            "ageMs":age.as_millis(),
            "stale":false,
            "pagesInputPerSecond":null,
            "pageReadsPerSecond":null,
            "pagingMeaning":VIEW_SCOPE,
        }))
    }
}

#[derive(Clone)]
enum Outcome {
    Pending,
    Complete(Option<Arc<Sample>>),
}

struct Attempt {
    start: Instant,
    reply: watch::Receiver<Outcome>,
}

impl Attempt {
    fn reusable(&self, now: Instant) -> bool {
        // Never start another worker while the existing one is in flight,
        // even after timeout. A failed/closed worker can retry after INTERVAL.
        now.saturating_duration_since(self.start) < INTERVAL
            || (self.reply.has_changed().is_ok()
                && matches!(*self.reply.borrow(), Outcome::Pending))
    }
}

#[derive(Clone, Default)]
pub(super) struct HostMemory(Arc<Mutex<Option<Attempt>>>);

impl HostMemory {
    fn attempt(&self) -> Option<watch::Receiver<Outcome>> {
        let now = Instant::now();
        let mut cache = self.0.lock().ok()?;
        if let Some(existing) = cache.as_ref()
            && existing.reusable(now)
        {
            return Some(existing.reply.clone());
        }
        let (send, reply) = watch::channel(Outcome::Pending);
        tokio::task::spawn_blocking(move || {
            send.send_replace(Outcome::Complete(Sample::take().map(Arc::new)));
        });
        *cache = Some(Attempt {
            start: now,
            reply: reply.clone(),
        });
        Some(reply)
    }

    /// Only called on the positive authenticated Diagnostics view, never
    /// the strict server support export, health, startup or workspace parser.
    pub(super) async fn project(&self, report: &mut Value) {
        if report["ok"] != true || !resource_receiver(report) {
            return;
        }
        let Some(mut reply) = self.attempt() else {
            return;
        };
        let wait = async {
            loop {
                match reply.borrow_and_update().clone() {
                    Outcome::Complete(sample) => return sample,
                    Outcome::Pending => (),
                }
                if reply.changed().await.is_err() {
                    return None;
                }
            }
        };
        if let Ok(Some(sample)) = tokio::time::timeout(WAIT, wait).await
            && let Some(pressure) = sample.pressure(Instant::now())
        {
            attach(report, pressure);
        }
    }
}

fn resource_receiver(report: &Value) -> bool {
    match report.get("resourceDiagnostics") {
        Some(Value::Null) => true,
        Some(Value::Object(resources)) => resources.get("host").is_some_and(Value::is_object),
        _ => false,
    }
}

fn attach(report: &mut Value, pressure: Value) {
    let suffix = format!(
        "\n\nHost resources (diagnostic only):\n  Physical available / total bytes: {} / {}; source: linux-proc-meminfo.",
        pressure["physicalAvailableBytes"], pressure["physicalTotalBytes"],
    );
    // Do not overwrite the normal exact scoped repository admission lane.
    report["resourceDiagnostics"]["host"]["pressure"] = pressure;
    if let Some(rows) = report["findings"].as_array_mut() {
        for row in rows {
            if row["code"] == "diagnostics_unavailable" && row["impact"] == UNCHECKED_MESSAGE {
                row["impact"] = json!(COLLECTED_NOTE);
            }
        }
    }
    if let Some(previous) = report["reportText"].as_str() {
        let mut revised = previous.replace(UNCHECKED_MESSAGE, COLLECTED_NOTE);
        revised.push_str(&suffix);
        const TEXT_CAP: usize = 30_000;
        if revised.len() > TEXT_CAP {
            revised.truncate(revised.floor_char_boundary(TEXT_CAP));
            revised.push_str("\n[diagnostic text truncated]");
        }
        report["reportText"] = json!(revised);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_accepts_exact_kernel_bytes_and_rejects_untrusted_guesses() {
        assert_eq!(
            Memory::parse(
                b"MemTotal:  4096 kB\nMemAvailable: 2 kB\nCommitLimit: 6 kB\nCommitted_AS: 7 kB\n"
            ),
            Some(Memory {
                total: 4_194_304,
                available: 2048,
                commit_used: Some(7168),
                commit_limit: Some(6144),
            })
        );
        assert_eq!(
            Memory::parse(b"MemTotal: 100 kB\nMemAvailable: 0 kB\nMemFree: 3 kB\n")
                .unwrap()
                .available,
            0
        );
        for input in [
            &b""[..],
            b"MemTotal: 100 kB\nMemFree: 3 kB\n",
            b"MemTotal: 100 kB\nMemAvailable: 4 kB\nMemAvailable: 3 kB\n",
            b"MemTotal: 100 kB\nMemAvailable: 103 kB\n",
            b"MemTotal: 0 kB\nMemAvailable: 0 kB\n",
            b"MemTotal: 100 kB\nMemAvailable: +3 kB\n",
            b"MemTotal: 100 kB\nMemAvailable: 3 B\n",
            b"MemTotal: 100 kB\nMemAvailable: 3 kB\nCommitLimit: 9007199254740991 kB\n",
            b"MemTotal: 100 kB\nMemAvailable: 3 kB\nCommitted_AS: 18446744073709551615 kB\n",
            b"MemTotal: 100 kB\nMemAvailable: 3 kB",
        ] {
            assert_eq!(Memory::parse(input), None, "{input:?}");
        }
        assert!(Memory::parse(&vec![b' '; CAP + 1]).is_none());
    }

    #[test]
    fn pressure_uses_age_and_preserves_authorized_lane() {
        let clock = Instant::now();
        let sample = Sample {
            memory: Memory {
                total: 4096,
                available: 2048,
                commit_used: Some(7168),
                commit_limit: Some(6144),
            },
            sampled_at_ms: 123,
            clock,
        };
        assert!(
            sample
                .pressure(clock + STALE_AFTER + Duration::from_nanos(1))
                .is_none()
        );
        let pressure = sample.pressure(clock + INTERVAL).unwrap();
        assert_eq!(pressure["ageMs"], 5000);
        assert_eq!(pressure["commitAvailableBytes"], 0);
        let lane = json!({"repositoryQuery":{"limit":1,"active":1,"queued":0}});
        let mut report = json!({"ok":true,"resourceDiagnostics":{"host":{"lanes":lane.clone()}},
            "findings":[{"code":"diagnostics_unavailable","impact":UNCHECKED_MESSAGE}],
            "reportText":UNCHECKED_MESSAGE});
        assert!(resource_receiver(&report));
        attach(&mut report, pressure);
        assert_eq!(report["resourceDiagnostics"]["host"]["lanes"], lane);
        assert_eq!(
            report["resourceDiagnostics"]["host"]["pressure"]["physicalTotalBytes"],
            4096
        );
        assert!(!report.to_string().contains(UNCHECKED_MESSAGE));
        assert!(
            report["reportText"]
                .as_str()
                .unwrap()
                .contains("2048 / 4096")
        );
    }

    #[test]
    fn attempt_coalesces_inflight_and_times_failed_sample_retries() {
        let start = Instant::now();
        let (send, reply) = watch::channel(Outcome::Pending);
        let attempt = Attempt { start, reply };
        assert!(attempt.reusable(start + INTERVAL + Duration::from_secs(30)));
        send.send_replace(Outcome::Complete(None));
        assert!(attempt.reusable(start + INTERVAL - Duration::from_nanos(1)));
        assert!(!attempt.reusable(start + INTERVAL));
    }
}
