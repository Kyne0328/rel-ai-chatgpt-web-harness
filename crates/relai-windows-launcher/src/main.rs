#![cfg_attr(windows, windows_subsystem = "windows")]

use std::ffi::OsStr;

#[cfg(all(feature = "portable-clipboard-turn", any(windows, test)))]
mod portable;
#[cfg(windows)]
mod windows;

#[cfg(all(test, not(windows), feature = "clipboard-launcher-turn"))]
#[path = "windows/process/clipboard/protocol.rs"]
mod clipboard_protocol_test;

const REFUSED: i32 = 78;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StartMode {
    Foreground,
    Background,
    Updated,
    #[cfg(all(windows, test))]
    InertBackendHelp,
}

impl StartMode {
    fn parse<'a>(mut args: impl Iterator<Item = &'a OsStr>) -> Option<Self> {
        let first = args.next();
        if args.next().is_some() {
            return None;
        }
        match first {
            None => Some(Self::Foreground),
            Some(value) if value == "--background" => Some(Self::Background),
            Some(value) if value == "--updated" => Some(Self::Updated),
            _ => None,
        }
    }

    fn argument(self) -> &'static str {
        match self {
            Self::Foreground => "",
            Self::Background => "--background",
            Self::Updated => "--updated",
            #[cfg(all(windows, test))]
            Self::InertBackendHelp => "--help",
        }
    }
}

struct ExpectedImage {
    version: &'static str,
    bytes: u64,
    sha256: &'static str,
}

impl ExpectedImage {
    fn parse(version: &'static str, bytes: &'static str, sha256: &'static str) -> Option<Self> {
        if version.is_empty()
            || version.len() > 64
            || !version
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".+-".contains(&byte))
            || !version.as_bytes()[0].is_ascii_digit()
            || !version
                .split('.')
                .next()?
                .bytes()
                .all(|byte| byte.is_ascii_digit())
            || bytes.starts_with('0')
            || !bytes.bytes().all(|byte| byte.is_ascii_digit())
            || sha256.len() != 64
            || !sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        let bytes = bytes.parse().ok()?;
        if !(64..=512 * 1024 * 1024).contains(&bytes) {
            return None;
        }
        Some(Self {
            version,
            bytes,
            sha256,
        })
    }

    #[cfg(windows)]
    fn compiled() -> Option<Self> {
        Self::parse(
            option_env!("RELAI_WINDOWS_BOOTSTRAP_PACKAGE_VERSION")?,
            option_env!("RELAI_WINDOWS_BOOTSTRAP_ELECTRON_BYTES")?,
            option_env!("RELAI_WINDOWS_BOOTSTRAP_ELECTRON_SHA256")?,
        )
    }

    #[cfg(windows)]
    fn compiled_backend() -> Option<Self> {
        Self::parse(
            option_env!("RELAI_WINDOWS_BOOTSTRAP_PACKAGE_VERSION")?,
            option_env!("RELAI_WINDOWS_BOOTSTRAP_BACKEND_BYTES")?,
            option_env!("RELAI_WINDOWS_BOOTSTRAP_BACKEND_SHA256")?,
        )
    }
}

fn main() {
    #[cfg(all(windows, feature = "native-portable-main"))]
    {
        let version = option_env!("RELAI_WINDOWS_BOOTSTRAP_PACKAGE_VERSION").unwrap_or_default();
        let image = |bytes, sha| ExpectedImage::parse(version, bytes, sha);
        if let Some(desktop) = image(
            option_env!("RELAI_PORTABLE_NATIVE_DESKTOP_BYTES").unwrap_or_default(),
            option_env!("RELAI_PORTABLE_NATIVE_DESKTOP_SHA256").unwrap_or_default(),
        ) && let Some(mcp) = image(
            option_env!("RELAI_PORTABLE_NATIVE_MCP_BYTES").unwrap_or_default(),
            option_env!("RELAI_PORTABLE_NATIVE_MCP_SHA256").unwrap_or_default(),
        ) && let Some(status) = windows::run_native_portable(&desktop, &mcp).ok()
        {
            std::process::exit(status as i32);
        }
        std::process::exit(REFUSED);
    }
    #[cfg(all(windows, feature = "portable-clipboard-turn", not(feature = "native-portable-main")))]
    {
        if let Some(expected) = ExpectedImage::compiled()
            && let Some(backend) = ExpectedImage::compiled_backend()
            && let Some(archive) = ExpectedImage::parse(
                expected.version,
                option_env!("RELAI_WINDOWS_BOOTSTRAP_PORTABLE_ASAR_BYTES").unwrap_or_default(),
                option_env!("RELAI_WINDOWS_BOOTSTRAP_PORTABLE_ASAR_SHA256").unwrap_or_default(),
            )
            && let Ok(status) = windows::run_portable(&expected, &backend, &archive)
        {
            std::process::exit(status as i32);
        }
    }
    #[cfg(all(windows, not(feature = "portable-clipboard-turn")))]
    {
        use std::io::Write;
        let args: Vec<_> = std::env::args_os().skip(1).take(2).collect();
        if let Some(mode) = StartMode::parse(args.iter().map(|value| value.as_os_str()))
            && let Some(expected) = ExpectedImage::compiled()
            && let Some(backend) = ExpectedImage::compiled_backend()
            && let Ok(status) = windows::run(mode, &expected, &backend)
        {
            std::process::exit(status as i32);
        }
        let _ = writeln!(
            std::io::stderr().lock(),
            "RELAI_WINDOWS_INSTALLED_BOOTSTRAP=refused"
        );
    }
    std::process::exit(REFUSED);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_normal_installed_invocations_can_select_a_role() {
        assert_eq!(
            StartMode::parse([].into_iter()),
            Some(StartMode::Foreground)
        );
        for (value, mode) in [
            ("--background", StartMode::Background),
            ("--updated", StartMode::Updated),
        ] {
            assert_eq!(
                StartMode::parse([OsStr::new(value)].into_iter()),
                Some(mode)
            );
            assert_eq!(mode.argument(), value);
        }
        for value in [
            "--hidden",
            "--updated=true",
            "--installed-mcp-action",
            "--help",
            "program.exe",
        ] {
            assert_eq!(StartMode::parse([OsStr::new(value)].into_iter()), None);
        }
        assert_eq!(
            StartMode::parse(["--background", "--updated"].into_iter().map(OsStr::new)),
            None
        );
    }

    #[test]
    fn expected_custody_values_must_be_bounded_canonical_and_complete() {
        const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let image = ExpectedImage::parse("1.3.0", "268435456", SHA).unwrap();
        assert_eq!(
            (image.version, image.bytes, image.sha256),
            ("1.3.0", 268435456, SHA)
        );
        for invalid in [
            "",
            "0",
            "063",
            "63",
            "536870913",
            "+64",
            "64 ",
            "999999999999999999999999999",
        ] {
            assert!(ExpectedImage::parse("1.3.0", invalid, SHA).is_none());
        }
        for invalid in ["", " 1.3.0", "../1.3.0", ".1", "v1.3.0"] {
            assert!(ExpectedImage::parse(invalid, "64", SHA).is_none());
        }
        assert!(
            ExpectedImage::parse(
                "1.3.0",
                "64",
                "A123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            )
            .is_none()
        );
    }
}
