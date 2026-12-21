//! The installed Linux action launches one fixed system association helper.
//! Never evaluates URI text, a command line, BROWSER, or the caller's PATH.
use std::{
    fs,
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) const UNAVAILABLE: &str = "NATIVE_DESKTOP_OPEN_URI_UNAVAILABLE";
const UNKNOWN: &str = "NATIVE_DESKTOP_OPEN_URI_OUTCOME_UNKNOWN";
const OPEN_PATH_UNAVAILABLE: &str = "NATIVE_DESKTOP_OPEN_PATH_UNAVAILABLE";
const OPEN_PATH_UNKNOWN: &str = "NATIVE_DESKTOP_OPEN_PATH_OUTCOME_UNKNOWN";
const XDG_OPEN: &str = "/usr/bin/xdg-open";
const ASSOCIATION_ENV: &[&str] = &[
    "HOME",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_CONFIG_DIRS",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "XDG_CURRENT_DESKTOP",
    "DESKTOP_SESSION",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scheme {
    Web,
    Mail,
}

impl Scheme {
    pub(super) fn admit(uri: &str) -> Result<Self, &'static str> {
        // The trusted host already performed stock WHATWG normalization. The
        // native boundary must independently constrain the argument's scheme
        // and prove it is one absolute URI, never an option or a path.
        if uri.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(UNAVAILABLE);
        }
        if let Some(web) = uri
            .strip_prefix("http://")
            .or_else(|| uri.strip_prefix("https://"))
        {
            if !web
                .split(['/', '?', '#'])
                .next()
                .is_some_and(|host| !host.is_empty() && !host.contains(char::is_whitespace))
            {
                return Err(UNAVAILABLE);
            }
            Ok(Self::Web)
        } else if uri.starts_with("mailto:") {
            Ok(Self::Mail)
        } else {
            Err(UNAVAILABLE)
        }
    }

    const fn helper(self) -> &'static str {
        match self {
            Self::Web => XDG_OPEN,
            Self::Mail => "/usr/bin/xdg-email",
        }
    }
}

// The stock JS owner sends WHATWG URL.href to Electron; its Linux shell
// then sends Chromium 156 GURL::spec() to xdg-utils. On that normalized
// input, preserve opaque mailto paths (including existing % escapes), and
// reproduce the extra character escapes in Chromium's Query/UserInfo and
// hierarchical Path encoders. Keep this separate from the public href.
fn stock_helper_argument(uri: &str) -> Result<String, &'static str> {
    Scheme::admit(uri)?;
    let uri = uri.trim_end_matches(' ');
    let (without_fragment, fragment) = uri
        .split_once('#')
        .map_or((uri, None), |(a, b)| (a, Some(b)));
    let (absolute, query) = without_fragment
        .split_once('?')
        .map_or((without_fragment, None), |(a, b)| (a, Some(b)));
    let (scheme, tail) = absolute.split_once(':').ok_or(UNAVAILABLE)?;
    let mut result = String::with_capacity(uri.len());
    result.push_str(scheme);
    result.push(':');
    let path = if let Some(after_slashes) = tail.strip_prefix("//") {
        result.push_str("//");
        let (authority, path) = after_slashes
            .find('/')
            .map_or((after_slashes, ""), |at| after_slashes.split_at(at));
        if let Some((userinfo, host)) = authority.rsplit_once('@') {
            result.push_str(&userinfo.replace('\'', "%27"));
            result.push('@');
            result.push_str(host);
        } else {
            result.push_str(authority);
        }
        path
    } else {
        tail
    };
    if tail.starts_with('/') {
        for ch in path.chars() {
            match ch {
                '|' => result.push_str("%7C"),
                '^' => result.push_str("%5E"),
                _ => result.push(ch),
            }
        }
    } else {
        // GURL routes ordinary mailto through the generic opaque-path
        // canonicalizer, not the historical mailto-only canonicalizer.
        result.push_str(path);
    }
    if let Some(query) = query {
        result.push('?');
        result.push_str(&query.replace('\'', "%27"));
    }
    if let Some(fragment) = fragment {
        result.push('#');
        result.push_str(fragment);
    }
    Ok(result)
}

type Stamp = (u64, u64, u64, i64, i64, i64, i64);
fn system_stamp(path: &Path) -> Result<Stamp, &'static str> {
    // The app is unprivileged. A system helper is pinned to trusted root-owned
    // directories and unchanged package file identity, not resolved via PATH.
    for ancestor in ["/usr", "/usr/bin"] {
        let directory = fs::symlink_metadata(ancestor).map_err(|_| UNAVAILABLE)?;
        if !directory.is_dir() || directory.uid() != 0 || directory.mode() & 0o022 != 0 {
            return Err(UNAVAILABLE);
        }
    }
    let m = fs::symlink_metadata(path).map_err(|_| UNAVAILABLE)?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o7022 != 0 || m.mode() & 0o111 == 0 {
        return Err(UNAVAILABLE);
    }
    Ok((
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    ))
}

pub(super) struct Launch {
    scheme: Scheme,
    stamp: Stamp,
    argument: String,
}

impl Launch {
    pub(super) fn prepare(uri: &str) -> Result<Self, &'static str> {
        let scheme = Scheme::admit(uri)?;
        let argument = stock_helper_argument(uri)?;
        let stamp = system_stamp(Path::new(scheme.helper()))?;
        Ok(Self {
            scheme,
            stamp,
            argument,
        })
    }

    fn command(&self) -> Command {
        let mut command = association_command(self.scheme.helper());
        command.arg(&self.argument);
        command
    }

    pub(super) fn spawn_once(
        self,
        before_dispatch: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        spawn_association(
            self.command(),
            self.scheme.helper(),
            self.stamp,
            UNAVAILABLE,
            UNKNOWN,
            before_dispatch,
        )
    }
}

fn association_command(helper: &'static str) -> Command {
    let mut command = Command::new(helper);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("MM_NOTTTY", "1")
        .envs(
            ASSOCIATION_ENV
                .iter()
                .filter_map(|key| std::env::var_os(key).map(|value| (*key, value))),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    command
}

fn spawn_association(
    mut command: Command,
    helper: &'static str,
    stamp: Stamp,
    unavailable: &'static str,
    unknown: &'static str,
    before_dispatch: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if system_stamp(Path::new(helper)).map_err(|_| unavailable)? != stamp {
        return Err(unavailable);
    }
    before_dispatch()?;
    // Success means the fixed OS association helper started; not that the
    // selected app opened the item. Never retry or claim rollback.
    let _association = command.spawn().map_err(|_| unknown)?;
    Ok(())
}

/// This launcher only receives the original name of a separately pinned
/// configured item. Do not substitute a physical path or /proc fd name: the
/// desktop association consumes the lexical filename. Downstream handlers
/// resolve that pathname after dispatch, as with stock OpenPath.
pub(in crate::installed_action_protocol) struct PathLaunch {
    path: PathBuf,
    stamp: Stamp,
}

impl PathLaunch {
    pub(in crate::installed_action_protocol) fn prepare(path: &Path) -> Result<Self, &'static str> {
        if !path.is_absolute() || path.parent().is_none() {
            return Err(OPEN_PATH_UNAVAILABLE);
        }
        Ok(Self {
            path: path.to_owned(),
            stamp: system_stamp(Path::new(XDG_OPEN)).map_err(|_| OPEN_PATH_UNAVAILABLE)?,
        })
    }

    fn command(&self) -> Result<Command, &'static str> {
        let mut command = association_command(XDG_OPEN);
        command
            .arg(&self.path)
            .current_dir(self.path.parent().ok_or(OPEN_PATH_UNAVAILABLE)?);
        Ok(command)
    }

    pub(in crate::installed_action_protocol) fn spawn_once(
        self,
        before_dispatch: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        spawn_association(
            self.command()?,
            XDG_OPEN,
            self.stamp,
            OPEN_PATH_UNAVAILABLE,
            OPEN_PATH_UNKNOWN,
            before_dispatch,
        )
    }
}

const GTK_LAUNCH: &str = "/usr/bin/gtk-launch";
const APP_UNAVAILABLE: &str = "NATIVE_DESKTOP_APPLICATION_UNAVAILABLE";
const APP_UNKNOWN: &str = "NATIVE_DESKTOP_APPLICATION_OUTCOME_UNKNOWN";
const APP_FAILED: &str = "NATIVE_DESKTOP_APPLICATION_FAILED";

/// gtk-launch resolves the original single desktop ID, with or without
/// .desktop. As in stock Electron, success requires the launcher's exit 0,
/// not merely successfully spawning the helper. Never invoke a shell.
pub(super) struct ApplicationLaunch {
    application: String,
    stamp: Stamp,
}

impl ApplicationLaunch {
    fn allowed(id: &str) -> bool {
        !id.is_empty()
            && id.encode_utf16().count() <= 200
            && relai_config_domain::config::trim(id) == id
            && !id.starts_with('-')
            && !id
                .bytes()
                .any(|b| b.is_ascii_control() || matches!(b, b'/' | b'\\' | b':'))
    }

    pub(super) fn prepare(application: &str) -> Result<Self, &'static str> {
        if !Self::allowed(application) {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(Self {
            application: application.to_owned(),
            stamp: system_stamp(Path::new(GTK_LAUNCH)).map_err(|_| APP_UNAVAILABLE)?,
        })
    }

    fn command(&self) -> Command {
        let mut command = association_command(GTK_LAUNCH);
        command.arg(&self.application);
        command
    }

    pub(super) fn launch_once(
        self,
        before_dispatch: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let mut command = self.command();
        if system_stamp(Path::new(GTK_LAUNCH)).map_err(|_| APP_UNAVAILABLE)? != self.stamp {
            return Err(APP_UNAVAILABLE);
        }
        let owner = std::process::id();
        // SAFETY: only libc syscalls and OS error construction in the forked
        // child. Do not leave a waiting launcher behind if its owner dies.
        // The death signal is cleared by Linux on fork, not set on the app.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() as u32 != owner {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        before_dispatch()?;
        let mut child = command.spawn().map_err(|_| APP_FAILED)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) if status.code().is_some() => return Err(APP_FAILED),
                Ok(Some(_)) => return Err(APP_UNKNOWN),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(APP_UNKNOWN);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_id_is_a_single_literal_and_requires_stock_utf16_limits() {
        for id in [
            "org.example.Inert",
            "org.example.Inert.desktop",
            "A ; $B",
            "Named App",
        ] {
            assert!(ApplicationLaunch::allowed(id));
            let launch = ApplicationLaunch {
                application: id.into(),
                stamp: (0, 0, 0, 0, 0, 0, 0),
            };
            let command = launch.command();
            assert_eq!(command.get_program(), "/usr/bin/gtk-launch");
            assert_eq!(command.get_args().collect::<Vec<_>>(), [id]);
        }
        for id in [
            "",
            " a",
            "\u{feff}a",
            "a ",
            "--help",
            "./a",
            "a\\b",
            "a:b",
            "a\0b",
            "a\nb",
            "a\u{7f}b",
        ] {
            assert!(!ApplicationLaunch::allowed(id));
        }
        assert!(ApplicationLaunch::allowed(&"😀".repeat(100)));
        assert!(!ApplicationLaunch::allowed(&"😀".repeat(101)));
    }

    #[test]
    fn only_the_single_admitted_uri_and_desktop_association_env_reach_the_fixed_program() {
        let uri = "https://relai.invalid/a?and=1%26two#fragment";
        let launch = Launch {
            scheme: Scheme::Web,
            stamp: (0, 0, 0, 0, 0, 0, 0),
            argument: stock_helper_argument(uri).unwrap(),
        };
        let command = launch.command();
        assert_eq!(command.get_program(), "/usr/bin/xdg-open");
        assert_eq!(command.get_args().collect::<Vec<_>>(), [uri]);
        let env = command
            .get_envs()
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            env.get(std::ffi::OsStr::new("PATH")).copied().flatten(),
            Some(std::ffi::OsStr::new("/usr/bin:/bin"))
        );
        assert!(env.keys().all(|key| key.to_str().is_some_and(|s| matches!(
            s,
            "PATH" | "MM_NOTTTY"
        )
            || ASSOCIATION_ENV.contains(&s))));
        for name in [
            "BROWSER",
            "LD_PRELOAD",
            "REL_AI_MCP_TOKEN",
            "REL_AI_MCP_STATE_DIR",
            "REL_AI_REQUEST_STATE_KEY",
        ] {
            assert!(!env.contains_key(std::ffi::OsStr::new(name)));
        }
    }

    #[test]
    fn open_path_preserves_the_original_single_argument_and_its_parent() {
        let path = PathBuf::from("/inert/workspace/a # folder/link %.txt");
        let launch = PathLaunch {
            path: path.clone(),
            stamp: (0, 0, 0, 0, 0, 0, 0),
        };
        let command = launch.command().unwrap();
        assert_eq!(command.get_program(), "/usr/bin/xdg-open");
        assert_eq!(command.get_args().collect::<Vec<_>>(), [path.as_os_str()]);
        assert_eq!(command.get_current_dir(), path.parent());
        assert!(PathLaunch::prepare(Path::new("relative")).is_err());
        assert!(PathLaunch::prepare(Path::new("/")).is_err());
    }

    #[test]
    fn helper_canonicalization_keeps_public_mailbox_and_fragment_semantics() {
        for (input, expected) in [
            (
                "mailto:fixture@uri-fixture.invalid",
                "mailto:fixture@uri-fixture.invalid",
            ),
            (
                "mailto:fixture%2Btag@uri-fixture.invalid?subject=Sam's%20note",
                "mailto:fixture%2Btag@uri-fixture.invalid?subject=Sam%27s%20note",
            ),
            (
                "mailto:one@uri-fixture.invalid, two@uri-fixture.invalid#my'fragment",
                "mailto:one@uri-fixture.invalid, two@uri-fixture.invalid#my'fragment",
            ),
            (
                "mailto:/inert|path?subject=simple",
                "mailto:/inert%7Cpath?subject=simple",
            ),
            (
                "https://fixture'alias@uri-fixture.invalid/safe|route?word=Sam%27s#marker'part",
                "https://fixture%27alias@uri-fixture.invalid/safe%7Croute?word=Sam%27s#marker'part",
            ),
            (
                "http://uri-fixture.invalid/encoded%7c?q=one%20two",
                "http://uri-fixture.invalid/encoded%7c?q=one%20two",
            ),
        ] {
            assert_eq!(stock_helper_argument(input).as_deref(), Ok(expected));
        }
    }

    #[test]
    fn exact_three_schemes_select_the_stock_fixed_helpers() {
        for input in [
            "http://relai.invalid/",
            "https://relai.invalid/a%20b?test=a%26b#part",
        ] {
            assert_eq!(
                Scheme::admit(input).map(Scheme::helper),
                Ok("/usr/bin/xdg-open")
            );
        }
        for input in [
            "mailto:",
            "mailto:fixture@relai.invalid?subject=Inert%20test",
        ] {
            assert_eq!(
                Scheme::admit(input).map(Scheme::helper),
                Ok("/usr/bin/xdg-email")
            );
        }
        for input in [
            "",
            "gopher://relai.invalid",
            "file:///etc/passwd",
            "javascript:void(0)",
            "--help",
            "https://",
            "http:///foo",
            "https://relai.invalid/\nsecond",
            "mailto:x\0unused",
            " https://relai.invalid/",
        ] {
            assert!(Scheme::admit(input).is_err(), "{input:?}");
        }
    }
}
