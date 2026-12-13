//! The fixed system receipt has no request inputs or repository scope.
#[cfg(target_os = "linux")]
use crate::linux::{Authority, Limits, ProcessSpec, run_with_authority};
#[cfg(target_os = "linux")]
use std::{ffi::OsString, path::Path, sync::atomic::AtomicBool, time::Duration};

#[cfg(target_os = "linux")]
pub(crate) fn probe() -> Option<String> {
    let completed = run_with_authority(
        &ProcessSpec {
            executable: Path::new("/usr/bin/git"),
            cwd: Path::new("/"),
            args: &[OsString::from("--version")],
        },
        Limits {
            timeout: Duration::from_secs(3),
            max_stdout: 4096,
            max_stderr: 4096,
        },
        &AtomicBool::new(false),
        Authority::SystemGit,
    )
    .ok()?;
    version_receipt(
        completed.status.success(),
        &completed.stdout,
        &completed.stderr,
    )
    .map(str::to_owned)
}

/// Apple includes a build number. Validate it independently before returning
/// the same strict version shape the desktop already consumes on Linux.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn apple_receipt<'a>(success: bool, out: &'a [u8], err: &[u8]) -> Option<&'a str> {
    let line = std::str::from_utf8(out).ok()?.strip_suffix(")\n")?;
    let (version, build) = line.split_once(" (Apple Git-")?;
    if version.contains(['\r', '\n'])
        || build.split('.').count() > 3
        || !build
            .split('.')
            .all(|s| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    version_receipt(success, version.as_bytes(), err)
}

fn version_receipt<'a>(success: bool, out: &'a [u8], err: &[u8]) -> Option<&'a str> {
    if !success || !err.is_empty() {
        return None;
    }
    // The release displays trimmed stdout. Do not surface incidental output,
    // control sequences, arbitrary vendor text, private paths or stderr.
    let raw = std::str::from_utf8(out).ok()?;
    let line = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .unwrap_or(raw);
    let version = line.strip_prefix("git version ")?;
    let mut parts = version.split('.');
    let numeric = |s: &str| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit());
    for _ in 0..3 {
        if !numeric(parts.next()?) {
            return None;
        }
    }
    if let Some(suffix) = parts.next()
        && (!numeric(suffix.strip_prefix("rc").unwrap_or(suffix)) || parts.next().is_some())
    {
        return None;
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::version_receipt;
    #[test]
    fn developer_git_only_translates_a_complete_apple_build() {
        for input in [
            "git version 2.39.5 (Apple Git-154)\n",
            "git version 2.39.5 (Apple Git-154.1.2)\n",
        ] {
            assert_eq!(
                super::apple_receipt(true, input.as_bytes(), b""),
                Some("git version 2.39.5")
            );
            // The Apple suffix is not admitted by the Linux owner.
            assert_eq!(version_receipt(true, input.as_bytes(), b""), None);
        }
    }

    #[test]
    fn developer_git_rejects_nonzero_stderr_and_ambiguous_builds() {
        let control = b"git version 2.39.5 (Apple Git-154)\n";
        assert_eq!(super::apple_receipt(false, control, b""), None);
        assert_eq!(super::apple_receipt(true, control, b"unexpected"), None);
        for input in [
            &b"git version 2.39.5\n"[..],
            b"git version 2.39.5 (Apple Git-154)",
            b"git version 2.39.5 (Apple Git-154)\nmore\n",
            b"git version 2.39.5 (Apple Git-154)\n\n",
            b"git version 2.39.5\n (Apple Git-154)\n",
            b"git version 2.39.5 (Apple Git-)\n",
            b"git version 2.39.5 (Apple Git-154.)\n",
            b"git version 2.39.5 (Apple Git-154.1.2.3)\n",
            b"git version 2.39.5 (Apple Git-12345)\n",
            b"git version 2.39.5 (Apple Git-154/private)\n",
            b"git version 2.39.5 (Apple Git-154)\0\n",
            b"git version 2.39.5 (Apple Git-\xff)\n",
            b"git version 2.39.secret (Apple Git-154)\n",
            b"git version 2.39.5 (Other Git-154)\n",
        ] {
            assert_eq!(super::apple_receipt(true, input, b""), None);
        }
    }

    #[test]
    fn releases_are_trimmed_but_not_rewritten() {
        for (input, expected) in [
            ("git version 2.47.3\n", "git version 2.47.3"),
            ("git version 2.47.3\r\n", "git version 2.47.3"),
            ("git version 2.47.3.4", "git version 2.47.3.4"),
            ("git version 2.47.0.rc1\n", "git version 2.47.0.rc1"),
        ] {
            assert_eq!(version_receipt(true, input.as_bytes(), b""), Some(expected));
        }
    }
    #[test]
    fn error_stream_and_nonzero_exit_are_never_exposed() {
        assert_eq!(
            version_receipt(true, b"git version 2.47.3\n", b"unexpected"),
            None
        );
        assert_eq!(version_receipt(false, b"git version 2.47.3\n", b""), None);
    }
    #[test]
    fn arbitrary_or_ambiguous_output_is_not_a_version_receipt() {
        for input in [
            &b""[..],
            b"git version 2.",
            b"git version 2.4.",
            b"git version 2.4.0.",
            b"git version 2.4.0.1.1",
            b"git version 2.4.0.rc",
            b"git version 2.4.0.secret",
            b"git version 2.4.0 /private/home",
            b"git version 2.4.0\nsecret\n",
            b"git version 2.4.0\n\n",
            b"git version 2.4.0\x1b[1m",
            b"git version 2.4.0\0",
            b"git version 2.4.0\xff",
            b"git version 2.4.99999",
            b" git version 2.4.0",
            b"git version 2.4.0 ",
            b"git version 2.4.0\r",
        ] {
            assert_eq!(version_receipt(true, input, b""), None);
        }
        assert_eq!(version_receipt(true, &vec![b'x'; 4096], b""), None);
    }
}
