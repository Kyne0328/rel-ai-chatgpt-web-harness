//! Version-only admission. The desktop host retains the active offer, channel,
//! event generation, binary verification, and install lifecycle.
#![cfg(any(test, target_arch = "wasm32"))]

use std::cmp::Ordering;

const MAX_VERSION: usize = 256; // Node semver's MAX_LENGTH.
const MAX_CORE: u64 = 9_007_199_254_740_991; // Number.MAX_SAFE_INTEGER.

#[derive(Debug, PartialEq, Eq)]
#[repr(u32)]
enum Decision {
    Allow = 1,
    InvalidOffer = 2,
    InvalidInstalled = 3,
    NotNewer = 4,
    DownloadMismatch = 5,
}

struct Version<'a> {
    core: [u64; 3],
    pre: Option<&'a str>,
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn canonical_digits(s: &str) -> bool {
    digits(s) && (s.len() == 1 || !s.starts_with('0'))
}

impl Version<'_> {
    fn parse(s: &str, prerelease: bool) -> Option<Version<'_>> {
        if s.len() > MAX_VERSION {
            return None;
        }
        // The Node wrapper requires parsed.version === input, so "v", build
        // metadata, noncanonical numbers and whitespace do not enter here.
        let (core, pre) = match s.split_once('-') {
            Some((core, pre)) => {
                if !prerelease
                    || !pre.split('.').all(|id| {
                        !id.is_empty()
                            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                            && (!digits(id) || canonical_digits(id))
                    })
                {
                    return None;
                }
                (core, Some(pre))
            }
            None => (s, None),
        };
        let mut parts = core.split('.');
        let mut values = [0; 3];
        for value in &mut values {
            let part = parts.next()?;
            if !canonical_digits(part) {
                return None;
            }
            *value = part.parse::<u64>().ok().filter(|n| *n <= MAX_CORE)?;
        }
        if parts.next().is_some() {
            return None;
        }
        Some(Version { core: values, pre })
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre, other.pre) {
                (None, None) => Ordering::Equal,
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (Some(left), Some(right)) => {
                    let mut right = right.split('.');
                    for a in left.split('.') {
                        let Some(b) = right.next() else {
                            return Ordering::Greater;
                        };
                        if a == b {
                            continue;
                        }
                        // As in node-semver, stop at the first distinct raw
                        // identifiers, even if numeric rounding makes them equal.
                        return match (digits(a), digits(b)) {
                            // node-semver converts both numeric identifier strings
                            // to JS Number, even when they exceed MAX_SAFE_INTEGER.
                            (true, true) => a
                                .parse::<f64>()
                                .unwrap()
                                .total_cmp(&b.parse::<f64>().unwrap()),
                            (true, false) => Ordering::Less,
                            (false, true) => Ordering::Greater,
                            (false, false) => a.cmp(b),
                        };
                    }
                    if right.next().is_some() {
                        Ordering::Less
                    } else {
                        Ordering::Equal
                    }
                }
            })
    }
}

fn offer(left: &str, installed: &str, prerelease: bool) -> Decision {
    let Some(left) = Version::parse(left, prerelease) else {
        return Decision::InvalidOffer;
    };
    let Some(installed) = Version::parse(installed, true) else {
        return Decision::InvalidInstalled;
    };
    if left.compare(&installed) == Ordering::Greater {
        Decision::Allow
    } else {
        Decision::NotNewer
    }
}

fn downloaded(left: &str, expected: &str, prerelease: bool) -> Decision {
    if Version::parse(left, prerelease).is_some() && left == expected {
        Decision::Allow
    } else {
        Decision::DownloadMismatch
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::*;

    static mut INPUT: [u8; 2 * MAX_VERSION] = [0; 2 * MAX_VERSION];

    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        1
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn input_ptr() -> *mut u8 {
        (&raw mut INPUT).cast()
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn admit(kind: u32, left: u32, right: u32, prerelease: u32) -> u32 {
        // The module has no imports or shared memory. Use one private snapshot
        // of the two fixed input slots before parsing either length.
        let buf = unsafe { (&raw const INPUT).read() };
        fn field(bytes: &[u8], len: u32) -> &str {
            bytes
                .get(..len as usize)
                .and_then(|b| std::str::from_utf8(b).ok())
                .unwrap_or("")
        }
        let left = field(&buf[..MAX_VERSION], left);
        let right = field(&buf[MAX_VERSION..], right);
        match kind {
            1 => offer(left, right, prerelease == 1) as u32,
            2 => downloaded(left, right, prerelease == 1) as u32,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_offer_and_installed_versions_are_not_interchangeable() {
        for bad in [
            "",
            "v1.1.0",
            "1.1.0+build",
            "01.1.0",
            "1.1.0-001",
            "9007199254740992.0.0",
            "1.1.0-ç",
            "1.1.0-",
        ] {
            assert_eq!(offer(bad, "1.0.0", true), Decision::InvalidOffer, "{bad}");
            assert_eq!(
                offer("2.0.0", bad, false),
                Decision::InvalidInstalled,
                "{bad}"
            );
        }
        assert_eq!(
            offer("1.1.0-beta.1", "1.0.0", false),
            Decision::InvalidOffer
        );
        assert_eq!(offer("1.1.0", "1.1.0-beta.1", false), Decision::Allow);
        assert_eq!(
            offer("1.1.0-beta.2", "1.1.0-beta.10", true),
            Decision::NotNewer
        );
        assert_eq!(offer("1.1.0-beta.0", "1.1.0-beta", true), Decision::Allow);
        assert_eq!(
            offer("1.0.0-9007199254740993.z", "1.0.0-9007199254740992.a", true),
            Decision::NotNewer
        );
        assert_eq!(
            offer("9007199254740991.0.0", "1.0.0", false),
            Decision::Allow
        );
        assert_eq!(
            offer(&format!("1.1.0-{}", "a".repeat(250)), "1.0.0", true),
            Decision::Allow
        );
        assert_eq!(
            offer(&format!("1.1.0-{}", "a".repeat(251)), "1.0.0", true),
            Decision::InvalidOffer
        );
    }

    #[test]
    fn download_requires_exact_outstanding_offer_and_current_channel() {
        assert_eq!(
            downloaded("1.1.0-beta.1", "1.1.0-beta.1", true),
            Decision::Allow
        );
        assert_eq!(
            downloaded("1.1.0-beta.1", "1.1.0-beta.1", false),
            Decision::DownloadMismatch
        );
        assert_eq!(
            downloaded("1.1.0", "1.1.1", true),
            Decision::DownloadMismatch
        );
        assert_eq!(
            downloaded("1.1.0", " 1.1.0", true),
            Decision::DownloadMismatch
        );
        assert_eq!(
            downloaded("1.1.0+build", "1.1.0+build", true),
            Decision::DownloadMismatch
        );
        assert_eq!(downloaded("1.1.0", "", true), Decision::DownloadMismatch);
    }
}
