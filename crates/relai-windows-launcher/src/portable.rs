//! The extractor blocks in ExecWait. Nothing except an explicit terminal
//! handshake and the matching original Main exit allows another generation.
use std::ffi::{OsStr, OsString};

#[cfg(windows)]
pub(crate) const ROLE: &str = "windows-portable-electron";
#[cfg(windows)]
pub(crate) const ELECTRON: &str = "Rel.AI MCP Portable Electron.exe";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Intent {
    Restart,
    Logout,
}

impl Intent {
    pub(crate) fn decode(line: &[u8]) -> Option<(Self, String)> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Close<'a> {
            phase: &'a str,
            intent: &'a str,
            request_id: &'a str,
        }
        if line.len() > 160 || !line.ends_with(b"\n") {
            return None;
        }
        let Close {
            phase,
            intent,
            request_id: id,
        } = serde_json::from_slice(line).ok()?;
        if phase != "portableClose"
            || id.len() != 36
            || !id.bytes().enumerate().all(|(i, byte)| match i {
                8 | 13 | 18 | 23 => byte == b'-',
                14 => byte == b'4',
                19 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
                _ => byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'),
            })
        {
            return None;
        }
        let action = match intent {
            "restart" => Self::Restart,
            "logout" => Self::Logout,
            _ => return None,
        };
        let wire = |phase: &str| {
            format!("{{\"phase\":\"{phase}\",\"intent\":\"{intent}\",\"requestId\":\"{id}\"}}\n")
        };
        (wire("portableClose").as_bytes() == line).then(|| (action, wire("portableClosing")))
    }

    pub(crate) fn apply(self, status: u32, args: &mut Vec<OsString>) -> bool {
        match (self, status) {
            (Self::Restart, 118) => true,
            (Self::Logout, 119) => {
                args.retain(|arg| arg != "--background" && arg != "--hidden");
                true
            }
            _ => false,
        }
    }
}

// Re-encode argv, not a shell string or a caller-supplied executable.
// Match Win32 parsing: double runs of backslashes before quotes, including
// the closing delimiter. Preserve empty arguments and unpaired UTF-16 units.
pub(crate) fn command_tail(args: &[OsString]) -> Option<Vec<u16>> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    let mut out = Vec::new();
    for arg in args {
        let arg: &OsStr = arg.as_ref();
        #[cfg(windows)]
        let units = std::os::windows::ffi::OsStrExt::encode_wide(arg);
        #[cfg(not(windows))]
        let units = arg.to_str()?.encode_utf16();
        if !out.is_empty() {
            out.push(b' ' as u16);
        }
        out.push(QUOTE);
        let mut slashes = 0;
        for unit in units {
            if unit == 0 {
                return None;
            }
            if unit == SLASH {
                slashes += 1;
                continue;
            }
            let escapes = if unit == QUOTE {
                slashes * 2 + 1
            } else {
                slashes
            };
            out.extend(std::iter::repeat_n(SLASH, escapes));
            slashes = 0;
            out.push(unit);
        }
        out.extend(std::iter::repeat_n(SLASH, slashes * 2));
        out.push(QUOTE);
        if out.len() >= 32_767 {
            return None;
        }
    }
    Some(out)
}

pub(crate) fn observer_path(enabled: &str, nonce: &str) -> Option<String> {
    (enabled == "1"
        && nonce.len() == 32
        && nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then(|| format!(r"\\.\pipe\relai-portable-observer-{nonce}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observer_is_only_a_fixed_local_nonce_not_a_user_path() {
        let nonce = "123456789abcdef0123456789abcdef0";
        assert_eq!(
            observer_path("1", nonce).unwrap(),
            r"\\.\pipe\relai-portable-observer-123456789abcdef0123456789abcdef0"
        );
        for off in ["", "0", "01", "1\n", "true"] {
            assert!(observer_path(off, nonce).is_none());
        }
        for wrong in [
            nonce[..31].into(),
            nonce.to_uppercase(),
            format!("{nonce}0"),
            nonce.replace('a', "\\"),
            nonce.replace('b', "/"),
            nonce.replace('e', "\0"),
            nonce.replace('4', "探"),
            r"\\server\pipe\relai-portable-observer".into(),
        ] {
            assert!(observer_path("1", &wrong).is_none());
        }
    }

    #[test]
    fn only_a_complete_close_with_matching_original_exit_can_restart() {
        let id = "efca8eb6-e159-4e60-a3c0-e34f20b9b5c7";
        let close = format!(
            "{{\"phase\":\"portableClose\",\"intent\":\"restart\",\"requestId\":\"{id}\"}}\n"
        );
        let (intent, ack) = Intent::decode(close.as_bytes()).unwrap();
        assert_eq!(ack, close.replace("portableClose", "portableClosing"));
        assert_eq!(intent, Intent::Restart);
        for bad in [
            "".into(),
            close.trim_end().into(),
            ack,
            close.repeat(2),
            close.replace("restart", "spawn"),
            close.replace(id, "unrelated"),
            close.replace("\"restart\"", "\"restart\",\"args\":[]"),
            close.replace("\"restart\"", "\"restart\",\"intent\":\"logout\""),
        ] {
            assert!(Intent::decode(bad.as_bytes()).is_none());
        }
        let mut args: Vec<_> = [
            "--hidden",
            "--background",
            "--updated",
            "D:\\moved dir",
            "--hidden=yes",
            "λ",
        ]
        .map(OsString::from)
        .into();
        let original = args.clone();
        assert!(intent.apply(118, &mut args));
        assert!(!intent.apply(119, &mut args));
        let (logout, _) = Intent::decode(close.replace("restart", "logout").as_bytes()).unwrap();
        for bad in [0, 78, 118, 0xc0000005] {
            assert!(!logout.apply(bad, &mut args));
        }
        assert_eq!(args, original);
        assert!(logout.apply(119, &mut args));
        assert_eq!(args, original[2..]);
    }

    #[test]
    fn extractor_arguments_are_not_interpreted_as_a_program_or_shell() {
        let args = ["", "a b", "D:\\Portable\\", "中\"λ", "a\\\"b", "--hidden"].map(OsString::from);
        let command = String::from_utf16(&command_tail(&args).unwrap()).unwrap();
        assert_eq!(
            command,
            r#""" "a b" "D:\Portable\\" "中\"λ" "a\\\"b" "--hidden""#
        );
        assert_eq!(command_tail(&[]), Some(vec![]));
        assert!(command_tail(&["bad\0arg".into()]).is_none());
        assert!(command_tail(&["x".repeat(32_765).into()]).is_none());
    }
}
