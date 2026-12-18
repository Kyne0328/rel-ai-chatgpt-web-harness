//! Recognize the existing same-ID NSIS registration without changing OS state.
use super::refused;
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_WOW64_32KEY,
        KEY_WOW64_64KEY, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    },
};

const COMPAT: &str = r"Software\ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb";
const UNINSTALL: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb";

fn key_name(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

pub(super) fn same_ordinal(left: &OsStr, right: &OsStr) -> bool {
    let left: Vec<u16> = left.encode_wide().collect();
    let right: Vec<u16> = right.encode_wide().collect();
    if left.is_empty() || right.is_empty() || left.len() > 32768 || right.len() > 32768 {
        return false;
    }
    // SAFETY: both pointers and lengths refer to owned, live UTF-16 buffers.
    unsafe {
        CompareStringOrdinal(
            left.as_ptr(),
            left.len() as i32,
            right.as_ptr(),
            right.len() as i32,
            1,
        ) == CSTR_EQUAL
    }
}

fn same_root(left: &Path, right: &Path) -> bool {
    fn parts(path: &Path) -> Option<(u8, Vec<&OsStr>)> {
        let mut path = path.components();
        let Component::Prefix(prefix) = path.next()? else {
            return None;
        };
        let drive = match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
            _ => return None,
        };
        if path.next()? != Component::RootDir {
            return None;
        }
        let names = path
            .map(|item| match item {
                Component::Normal(name) => Some(name),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        (!names.is_empty()).then_some((drive, names))
    }
    let (Some((left_drive, left)), Some((right_drive, right))) = (parts(left), parts(right)) else {
        return false;
    };
    left_drive.eq_ignore_ascii_case(&right_drive)
        && left.len() == right.len()
        && left
            .into_iter()
            .zip(right)
            .all(|(lhs, rhs)| same_ordinal(lhs, rhs))
}

#[derive(Clone, Copy)]
enum InstallScope {
    CurrentUser,
    AllUsers,
}

impl InstallScope {
    fn hive(self) -> HKEY {
        match self {
            Self::CurrentUser => HKEY_CURRENT_USER,
            Self::AllUsers => HKEY_LOCAL_MACHINE,
        }
    }

    fn uninstall_suffix(self) -> &'static str {
        match self {
            Self::CurrentUser => " /currentuser",
            Self::AllUsers => " /allusers",
        }
    }
}

fn matches_uninstall(root: &Path, command: &OsStr, scope: InstallScope) -> bool {
    // Pinned NSIS installer's exact REG_SZ:
    //   "<install>\Uninstall Rel.AI MCP.exe" /currentuser|/allusers
    // Parse the text only. Never execute or open the victim path, interpret
    // arbitrary switches, or get directory authority from this string.
    let command: Vec<u16> = command.encode_wide().collect();
    let Some(command) = command.strip_prefix(&[u16::from(b'"')]) else {
        return false;
    };
    let Some(close) = command.iter().position(|unit| *unit == u16::from(b'"')) else {
        return false;
    };
    if !command[close + 1..]
        .iter()
        .copied()
        .eq(scope.uninstall_suffix().encode_utf16())
    {
        return false;
    }
    let fixed_basename: Vec<u16> = r"\Uninstall Rel.AI MCP.exe".encode_utf16().collect();
    if !command[..close].ends_with(&fixed_basename) {
        return false;
    }
    let image = OsString::from_wide(&command[..close]);
    let image = Path::new(&image);
    image.file_name() == Some(OsStr::new("Uninstall Rel.AI MCP.exe"))
        && image.parent().is_some_and(|parent| same_root(root, parent))
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: open returned this held registry handle once.
        unsafe { RegCloseKey(self.0) };
    }
}
impl Key {
    fn open(hive: HKEY, view: u32, path: &str) -> io::Result<Option<Self>> {
        let name = key_name(path);
        let mut key = null_mut();
        // SAFETY: only fixed readonly installed product registration is queried.
        match unsafe { RegOpenKeyExW(hive, name.as_ptr(), 0, view | KEY_QUERY_VALUE, &mut key) } {
            ERROR_FILE_NOT_FOUND => Ok(None),
            ERROR_SUCCESS => Ok(Some(Self(key))),
            _ => Err(refused()),
        }
    }

    fn string(&self, name: &str) -> io::Result<OsString> {
        let name = key_name(name);
        let mut bytes = 0;
        let mut kind = 0;
        // SAFETY: query size and type without exposing any caller buffer.
        if unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut kind,
                null_mut(),
                &mut bytes,
            )
        } != ERROR_SUCCESS
            || kind != REG_SZ
            || !(4..=65536).contains(&bytes)
            || bytes % 2 != 0
        {
            return Err(refused());
        }
        let mut data = vec![0_u16; bytes as usize / 2];
        // SAFETY: the bounded buffer has bytes bytes available to Win32.
        if unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        } != ERROR_SUCCESS
            || kind != REG_SZ
            || bytes as usize != data.len() * 2
            || data.pop() != Some(0)
            || data.contains(&0)
        {
            return Err(refused());
        }
        Ok(OsString::from_wide(&data))
    }
}

pub(super) fn require_role(root: &Path, version: &str) -> io::Result<()> {
    // NSIS supports custom dirs and both per-user and per-machine installs.
    // Both fixed records must match in one hive/view; taking one hint from
    // each hive would not prove a registered installation. Never traverse a
    // named candidate while checking registration: compare to the held root.
    for scope in [InstallScope::CurrentUser, InstallScope::AllUsers] {
        let hive = scope.hive();
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let (Ok(Some(compat)), Ok(Some(uninstall))) = (
                Key::open(hive, view, COMPAT),
                Key::open(hive, view, UNINSTALL),
            ) else {
                continue;
            };
            let (Ok(installed), Ok(shortcut), Ok(command), Ok(release)) = (
                compat.string("InstallLocation"),
                compat.string("ShortcutName"),
                uninstall.string("UninstallString"),
                uninstall.string("DisplayVersion"),
            ) else {
                continue;
            };
            if same_root(root, Path::new(&installed))
                && matches_uninstall(root, &command, scope)
                && shortcut == "Rel.AI MCP"
                && release == version
            {
                return Ok(());
            }
        }
    }
    Err(refused())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_role_comparison_validates_volume_and_all_components() {
        let installed = Path::new(r"C:\Programs\Rel.AI MCP");
        assert!(same_root(
            installed,
            Path::new(r"\\?\c:\PROGRAMS\Rel.AI MCP\")
        ));
        assert!(!same_root(installed, Path::new(r"D:\Programs\Rel.AI MCP")));
        assert!(!same_root(installed, Path::new(r"C:\Programsx\Rel.AI MCP")));
        assert!(!same_root(
            installed,
            Path::new(r"C:\Programs\temp\..\Rel.AI MCP")
        ));
        assert!(!same_root(installed, Path::new(r"\\host\share\Rel.AI MCP")));
    }

    #[test]
    fn nsis_registration_matches_the_exact_uninstaller_and_hive() {
        let installed = Path::new(r"C:\Users\Tést User\Applications\Rel.AI MCP");
        let user =
            r#""C:\Users\Tést User\Applications\Rel.AI MCP\Uninstall Rel.AI MCP.exe" /currentuser"#;
        assert!(matches_uninstall(
            installed,
            OsStr::new(user),
            InstallScope::CurrentUser
        ));
        assert!(!matches_uninstall(
            installed,
            OsStr::new(user),
            InstallScope::AllUsers
        ));
        let machine =
            r#""C:\Users\Tést User\Applications\Rel.AI MCP\Uninstall Rel.AI MCP.exe" /allusers"#;
        assert!(matches_uninstall(
            installed,
            OsStr::new(machine),
            InstallScope::AllUsers
        ));
        for bad in [
            r#"C:\Users\Tést User\Applications\Rel.AI MCP\Uninstall Rel.AI MCP.exe /currentuser"#,
            r#""C:\Users\Tést User\Applications\Rel.AI MCP\Uninstall Rel.AI MCP.exe" /currentuser /S"#,
            r#""C:\Users\Tést User\Applications\Rel.AI MCP\Uninstall Rel.AI MCP.exe" /currentuser "#,
            r#""C:\Users\Tést User\Applications\Rel.AI MCP\Rel.AI MCP.exe" /currentuser"#,
            r#""D:\Users\Tést User\Applications\Rel.AI MCP\Uninstall Rel.AI MCP.exe" /currentuser"#,
            r#""C:\Users\Tést User\Applications\Other\Uninstall Rel.AI MCP.exe" /currentuser"#,
            r#""C:\Users\Tést User\Applications\Other\..\Rel.AI MCP\Uninstall Rel.AI MCP.exe" /currentuser"#,
            r#""C:\Users\Tést User\Applications\Rel.AI MCP\Uninstall Rel.AI MCP.exe\" /currentuser"#,
            r#""C:\Users\Tést User\Applications\Rel.AI MCP\Uninstall Rel.AI MCP.exe\." /currentuser"#,
            r#""Uninstall Rel.AI MCP.exe" /currentuser"#,
        ] {
            assert!(!matches_uninstall(
                installed,
                OsStr::new(bad),
                InstallScope::CurrentUser
            ));
        }
    }
}
