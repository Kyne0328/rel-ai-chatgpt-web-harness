//! The extractor blocks in ExecWait. Nothing except an explicit terminal
//! handshake and the matching original Main exit allows another generation.
use std::ffi::{OsStr, OsString};

#[cfg(windows)]
pub(crate) const ROLE: &str = "windows-portable-electron";
#[cfg(windows)]
pub(crate) const ELECTRON: &str = "Rel.AI MCP Portable Electron.exe";

// PID and parent PID cannot by themselves establish a generation. A
// timestamp tied at either boundary is ambiguous and cannot authorize a wait.
#[cfg(any(test, all(windows, not(feature = "native-portable-main"))))]
pub(crate) fn during_main(birth: u64, candidate: u64, exit: u64) -> bool {
    birth != 0 && birth < candidate && candidate < exit
}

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

/// Native Portable does not implement command-line operations. It accepts only
/// a bounded vector of opaque named data and separates it from startup with a
/// launcher-owned delimiter. Reuse the stock Win32 quoting for every value.
#[cfg(any(feature = "native-portable-main", test))]
pub(crate) fn native_application_tail(
    args: impl IntoIterator<Item = OsString>,
) -> Option<Vec<u16>> {
    const LIMIT: usize = 8;
    let args: Vec<_> = args.into_iter().take(LIMIT + 1).collect();
    if args.is_empty() {
        return Some(Vec::new());
    }
    if args.len() > LIMIT {
        return None;
    }
    for arg in &args {
        let text = arg.to_str()?;
        let (name, value) = text.strip_prefix("--")?.split_once('=')?;
        if text.encode_utf16().count() > 256
            || text.chars().any(char::is_control)
            || value.trim().is_empty()
            || !name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            || name.len() > 48
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || matches!(
                name,
                "background"
                    | "hidden"
                    | "updated"
                    | "restart"
                    | "logout"
                    | "help"
                    | "version"
                    | "relai-preload-surface"
                    | "config"
                    | "state"
                    | "profile"
                    | "token"
                    | "role"
                    | "mode"
                    | "stdio"
                    | "installed-mcp-action"
                    | "initialize-local"
            )
        {
            return None;
        }
    }
    let separated = std::iter::once(OsString::from("--"))
        .chain(args)
        .collect::<Vec<_>>();
    command_tail(&separated).filter(|tail| tail.len() <= 1024)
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
    fn portable_helper_requires_strict_original_main_lifetime() {
        assert!(during_main(20, 21, 22));
        for child in [0, 19, 20, 22, 23, u64::MAX] {
            assert!(!during_main(20, child, 22));
        }
        assert!(!during_main(0, 21, 22));
        assert!(!during_main(20, 21, 0));
    }

    #[test]
    fn native_application_argv_is_bounded_data_not_a_launch_mode() {
        assert_eq!(native_application_tail([]), Some(Vec::new()));
        let data = ["--relai-portable-argv=space 中", "--label=quoted \"λ\"\\"];
        let expected = ["--", data[0], data[1]].map(OsString::from);
        assert_eq!(
            native_application_tail(data.map(OsString::from)),
            command_tail(&expected)
        );
        for disallowed in [
            "",
            " ",
            "--",
            "--background",
            "--hidden=true",
            "--updated=yes",
            "--mode=native",
            "--role=owner",
            "--config=elsewhere",
            "--installed-mcp-action=read",
            "--initialize-local=yes",
            "/S",
            "/D=elsewhere",
            "--x=",
            "--X=v",
            "doc.txt",
            "--=v",
            "--x=line\nforged",
            "--x=\0y",
            "--x=\t",
            "--x= ",
        ] {
            assert!(native_application_tail([OsString::from(disallowed)]).is_none());
        }
        let long = OsString::from(format!("--label={}", "x".repeat(257)));
        assert!(native_application_tail([long]).is_none());
        assert!(native_application_tail(std::iter::repeat_n(OsString::from("--a=1"), 9)).is_none());
        let escaping = OsString::from(format!("--label={}", "\\".repeat(240)));
        assert!(native_application_tail(std::iter::repeat_n(escaping, 4)).is_none());
    }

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
