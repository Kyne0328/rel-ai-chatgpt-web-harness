//! Affirmative evidence of a conventional, owned, immediately selected Linux Git tree.
//! Caller must already have authorized this exact root. False means inconclusive.
//! No Git process, discovery, hooks, ref resolution, or repository-supplied paths.
#[cfg(target_os = "linux")]
pub(super) fn probe(root: &std::path::Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::verify(root).unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = root;
        false
    }
}

/// The stock Projects view may show a bounded branch label for an already
/// configured exact root. This does not read a ref, config, index, worktree
/// file or dirty state, or confer any repository action.
pub(super) fn display_branch(root: &std::path::Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        linux::display_branch(root)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = root;
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        ffi::{CStr, CString},
        fs::{File, Metadata, OpenOptions},
        io::{self, Read},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{
                ffi::OsStrExt,
                fs::{MetadataExt, OpenOptionsExt},
            },
        },
        path::Path,
    };

    const NO_XDEV: u64 = 1;
    const NO_SYMLINKS: u64 = 4;
    const BENEATH: u64 = 8;
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }

    fn pin_at(fd: libc::c_int, name: &CStr, resolve: u64, dir: bool) -> io::Result<File> {
        let flags = libc::O_PATH | libc::O_CLOEXEC | if dir { libc::O_DIRECTORY } else { 0 };
        let how = OpenHow {
            flags: flags as u64,
            mode: 0,
            resolve,
        };
        // SAFETY: valid C string, POD Linux open_how, no borrowed fd ownership transfer.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                fd,
                name.as_ptr(),
                &how,
                size_of::<OpenHow>(),
            )
        };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            // SAFETY: openat2 returned a fresh owned descriptor.
            Ok(unsafe { File::from_raw_fd(fd as _) })
        }
    }
    fn pin(dir: &File, name: &CStr, is_dir: bool) -> io::Result<File> {
        pin_at(
            dir.as_raw_fd(),
            name,
            BENEATH | NO_SYMLINKS | NO_XDEV,
            is_dir,
        )
    }
    fn absent(dir: &File, name: &CStr) -> bool {
        matches!(pin(dir, name, false), Err(e) if e.raw_os_error() == Some(libc::ENOENT))
    }
    fn stable(a: &Metadata, b: &Metadata) -> bool {
        a.dev() == b.dev()
            && a.ino() == b.ino()
            && a.mode() == b.mode()
            && a.uid() == b.uid()
            && a.nlink() == b.nlink()
            && a.len() == b.len()
            && a.mtime() == b.mtime()
            && a.mtime_nsec() == b.mtime_nsec()
            && a.ctime() == b.ctime()
            && a.ctime_nsec() == b.ctime_nsec()
    }
    fn owned(m: &Metadata) -> bool {
        // SAFETY: geteuid has no preconditions. Shared-write layouts are out of scope.
        m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0
    }
    fn checked_dir(f: &File) -> Option<Metadata> {
        let m = f.metadata().ok()?;
        (m.is_dir() && owned(&m) && m.mode() & 0o500 == 0o500).then_some(m)
    }
    fn read_slot(dir: &File, name: &CStr, cap: u64) -> Option<(Vec<u8>, Metadata)> {
        // Obtain metadata without triggering device/socket/FIFO open behaviour.
        let p = pin(dir, name, false).ok()?;
        let m = p.metadata().ok()?;
        if !m.is_file() || !owned(&m) || m.nlink() != 1 || m.len() == 0 || m.len() > cap {
            return None;
        }
        // Only reopen the verified, still-pinned regular file. Do not reopen a mutable
        // repo pathname. O_NOATIME prevents read-side timestamp changes. No fallback.
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOATIME | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(format!("/proc/self/fd/{}", p.as_raw_fd()))
            .ok()?;
        if !stable(&m, &f.metadata().ok()?) {
            return None;
        }
        let mut buf = Vec::with_capacity(m.len() as usize);
        (&f).take(cap + 1).read_to_end(&mut buf).ok()?;
        (buf.len() as u64 == m.len() && stable(&m, &f.metadata().ok()?)).then_some((buf, m))
    }
    fn same(dir: &File, name: &CStr, m: &Metadata) -> bool {
        pin(dir, name, m.is_dir())
            .and_then(|f| f.metadata())
            .is_ok_and(|after| stable(m, &after))
    }
    fn project_path(root: &Path) -> Option<CString> {
        let bytes = root.as_os_str().as_bytes();
        if !root.is_absolute()
            || bytes.len() > 4095
            || bytes.len() <= 1
            || bytes[1..]
                .split(|b| *b == b'/')
                .any(|c| c.is_empty() || c == b"." || c == b".." || c == b".git")
        {
            return None;
        }
        CString::new(bytes).ok()
    }

    pub(super) fn display_branch(root: &Path) -> Option<String> {
        let path = project_path(root)?;
        let open_root = || pin_at(libc::AT_FDCWD, &path, NO_SYMLINKS, true);
        let root = open_root().ok()?;
        let rm = checked_dir(&root)?;
        let git = pin(&root, c".git", true).ok()?;
        let gm = checked_dir(&git)?;
        let objects = pin(&git, c"objects", true).ok()?;
        let om = checked_dir(&objects)?;
        let refs = pin(&git, c"refs", true).ok()?;
        let refs_m = checked_dir(&refs)?;
        let info = pin(&objects, c"info", true).ok()?;
        let im = checked_dir(&info)?;
        // Refuse detectable redirected Git layouts without reading any
        // configuration, alternate path, or ref selected by repository data.
        if [c"commondir", c"gitdir", c"config.worktree"]
            .into_iter()
            .any(|n| !absent(&git, n))
            || [c"alternates", c"http-alternates"]
                .into_iter()
                .any(|n| !absent(&info, n))
        {
            return None;
        }
        let (raw, hm) = read_slot(&git, c"HEAD", 1024)?;
        let label = head_label(&raw)?;
        (same(&git, c"HEAD", &hm)
            && same(&git, c"refs", &refs_m)
            && same(&objects, c"info", &im)
            && same(&git, c"objects", &om)
            && same(&root, c".git", &gm)
            && open_root()
                .and_then(|f| f.metadata())
                .is_ok_and(|after| stable(&rm, &after)))
        .then(|| label.to_owned())
    }

    fn head_label(raw: &[u8]) -> Option<&str> {
        // The Projects background label deliberately does not read .git/config.
        if !ordinary_head(raw, 40) {
            return None;
        }
        let value = raw.strip_suffix(b"\n").unwrap_or(raw);
        if let Some(name) = value.strip_prefix(b"ref: refs/heads/") {
            // Only this validated display label, never a path or ref lookup.
            return (name.len() <= 160)
                .then(|| std::str::from_utf8(name).ok())
                .flatten();
        }
        // The tagged porcelain classifier uses this exact detached label.
        Some("HEAD (no branch)")
    }

    pub(super) fn verify(root: &Path) -> Option<bool> {
        let path = project_path(root)?;
        let open_root = || pin_at(libc::AT_FDCWD, &path, NO_SYMLINKS, true);
        let root = open_root().ok()?;
        let rm = checked_dir(&root)?;
        let git = pin(&root, c".git", true).ok()?;
        let gm = checked_dir(&git)?;
        let objects = pin(&git, c"objects", true).ok()?;
        let om = checked_dir(&objects)?;
        let refs = pin(&git, c"refs", true).ok()?;
        let refs_m = checked_dir(&refs)?;
        // Require the fixed default objects/info directory; do not follow or
        // interpret any alternate, common-dir, config, or worktree path.
        let info = pin(&objects, c"info", true).ok()?;
        let im = checked_dir(&info)?;
        for key in [c"commondir", c"gitdir", c"config.worktree"] {
            if !absent(&git, key) {
                return None;
            }
        }
        for key in [c"alternates", c"http-alternates"] {
            if !absent(&info, key) {
                return None;
            }
        }
        let (head, hm) = read_slot(&git, c"HEAD", 1024)?;
        // Refuse nonstandard HEAD syntax before reading config. An exact
        // detached object name must also match the admitted repo format.
        if !ordinary_head(&head, 40) && !ordinary_head(&head, 64) {
            return None;
        }
        let (config, cm) = read_slot(&git, c"config", 32768)?;
        if !ordinary_head(&head, ordinary_object_width(&config)?) {
            return None;
        }
        Some(
            same(&git, c"HEAD", &hm)
                && same(&git, c"config", &cm)
                && same(&objects, c"info", &im)
                && same(&git, c"objects", &om)
                && same(&git, c"refs", &refs_m)
                && same(&root, c".git", &gm)
                && open_root()
                    .and_then(|f| f.metadata())
                    .is_ok_and(|after| stable(&rm, &after)),
        )
    }
    fn ordinary_head(raw: &[u8], object_width: usize) -> bool {
        let v = raw.strip_suffix(b"\n").unwrap_or(raw);
        if v.len() == object_width
            && v.iter()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return v.iter().any(|b| *b != b'0');
        }
        let Some(name) = v.strip_prefix(b"ref: refs/heads/") else {
            return false;
        };
        // Conservative ASCII branch-name subset; never use name as a path.
        name.split(|b| *b == b'/').all(|s| {
            !s.is_empty()
                && !s.starts_with(b".")
                && !s.ends_with(b".")
                && !s.ends_with(b".lock")
                && !s.windows(2).any(|p| p == b"..")
                && s.iter()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(b))
        })
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Section {
        Core,
        Extensions,
        User,
        Remote,
        Branch,
    }
    fn section(line: &str) -> Option<Section> {
        let h = line.strip_prefix('[')?.strip_suffix(']')?;
        if h.eq_ignore_ascii_case("core") {
            return Some(Section::Core);
        }
        if h.eq_ignore_ascii_case("extensions") {
            return Some(Section::Extensions);
        }
        if h.eq_ignore_ascii_case("user") {
            return Some(Section::User);
        }
        let (k, x) = h.split_once(' ')?;
        let id = x.strip_prefix('"')?.strip_suffix('"')?;
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        {
            return None;
        }
        if k.eq_ignore_ascii_case("remote") {
            Some(Section::Remote)
        } else if k.eq_ignore_ascii_case("branch") {
            Some(Section::Branch)
        } else {
            None
        }
    }
    fn ordinary_object_width(raw: &[u8]) -> Option<usize> {
        let Ok(s) = std::str::from_utf8(raw) else {
            return None;
        };
        if !s
            .bytes()
            .all(|b| b >= 0x20 && b != 0x7f || b"\t\r\n".contains(&b))
        {
            return None;
        }
        let mut current = None;
        let (mut bare, mut version) = (false, None);
        let (mut seen_extensions, mut sha256_format) = (false, false);
        let mut seen_core = std::collections::HashSet::new();
        for raw_line in s.split('\n') {
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            if line.len() > 4096
                || line.contains('\r')
                || line.trim_end_matches([' ', '\t']).ends_with('\\')
            {
                return None;
            }
            let line = line.trim_matches([' ', '\t']);
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            if line.starts_with('[') {
                current = section(line);
                if current.is_none() {
                    return None;
                }
                if current == Some(Section::Extensions) {
                    if seen_extensions {
                        return None;
                    }
                    seen_extensions = true;
                }
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                return None;
            };
            let key = k.trim_end_matches([' ', '\t']).to_ascii_lowercase();
            let value = v.trim_matches([' ', '\t']);
            // A small unambiguous subset of Git config, not a permissive INI parser.
            // No includes, continuations, escapes, inline comments, or external paths used.
            if value.is_empty() || value.contains(['"', '\\', '#', ';', '\t']) {
                return None;
            }
            match current {
                Some(Section::Core) => {
                    if !seen_core.insert(key.clone()) {
                        return None;
                    }
                    let low = value.to_ascii_lowercase();
                    match key.as_str() {
                        "repositoryformatversion" if low == "0" => version = Some(0),
                        "repositoryformatversion" if low == "1" => version = Some(1),
                        "bare" if low == "false" => bare = true,
                        "filemode" | "ignorecase" | "precomposeunicode" | "symlinks"
                            if matches!(&*low, "true" | "false") => {}
                        "logallrefupdates" if matches!(&*low, "true" | "false" | "always") => {}
                        "autocrlf" if matches!(&*low, "true" | "false" | "input") => {}
                        _ => return None,
                    }
                }
                // Only the real local SHA-256 layout; every other extension
                // remains unsupported, including reftable/redirects/includes.
                Some(Section::Extensions)
                    if key == "objectformat" && value == "sha256" && !sha256_format =>
                {
                    sha256_format = true;
                }
                Some(Section::User) if matches!(&*key, "name" | "email") => {}
                Some(Section::Remote) if matches!(&*key, "url" | "fetch" | "pushurl" | "push") => {}
                Some(Section::Branch) if matches!(&*key, "remote" | "merge" | "pushremote") => {}
                _ => return None,
            }
        }
        match (bare, version, seen_extensions, sha256_format) {
            (true, Some(0), false, false) => Some(40),
            (true, Some(1), true, true) => Some(64),
            _ => None,
        }
    }
}
