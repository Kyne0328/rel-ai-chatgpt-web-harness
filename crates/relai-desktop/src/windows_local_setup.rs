//! Windows-only first-run local service setup.
//!
//! The normal packaged service reuses this state through its existing
//! `REL_AI_MCP_CONFIG`/`REL_AI_MCP_STATE_DIR` contract.  This module owns only
//! the initial files: every directory and file is created with a protected
//! DACL for the current user, Local System, and Administrators.  It never uses
//! a shell, an ACL utility, a renderer value, or a credential on argv/env.

#![cfg(all(windows, feature = "windows-local-setup"))]

// The private fresh-Work stage is not compiled into ordinary desktop setup.
#[cfg(any(test, feature = "windows-unpublished-work-stage"))]
#[allow(dead_code)]
mod fresh_work_stage;

use serde_json::json;
use std::{
    ffi::OsStr,
    fs::File,
    io::Write,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{copy_nonoverlapping, null_mut},
};
use windows_sys::Win32::{
    Foundation::{GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, DACL_SECURITY_INFORMATION, GetAce,
        GetSecurityDescriptorControl, GetTokenInformation, IsValidAcl, IsValidSid, IsWellKnownSid,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SE_DACL_PRESENT, SE_DACL_PROTECTED,
        SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid,
        WinLocalSystemSid,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
        },
        Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    },
    Storage::FileSystem::{
        CREATE_NEW, CreateDirectoryW, CreateFileW, DELETE, FILE_ALL_ACCESS,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_BASIC_INFO, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_ID_INFO,
        FILE_INFO_BY_HANDLE_CLASS, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FileBasicInfo, FileDispositionInfo, FileIdInfo, FileRenameInfo,
        GetDriveTypeW, GetFileInformationByHandleEx, OPEN_EXISTING, READ_CONTROL,
        SetFileInformationByHandle,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
    System::WindowsProgramming::DRIVE_FIXED,
};
use zeroize::Zeroize;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_FILE_EXISTS: u32 = 80;
const ACE_ACCESS_ALLOWED: u8 = 0;
const ACE_INHERITED: u8 = 0x10;

#[derive(Clone, Debug, Eq, PartialEq)]
struct FileIdentity {
    volume_serial: u64,
    file_id: [u8; 16],
}

#[derive(Clone, Debug)]
struct CreatedFile {
    path: PathBuf,
    identity: FileIdentity,
}

pub(crate) struct SetupReceipt {
    config: CreatedFile,
    credentials: CreatedFile,
    // Keep the selected directory tree pinned during process admission and
    // profile publication, not just during the first two file renames.
    _pinned: PinnedDirectories,
}

struct CurrentUser {
    _token: OwnedHandle,
    storage: Vec<usize>,
}

impl CurrentUser {
    fn open() -> Result<Self, String> {
        let mut token: HANDLE = null_mut();
        // SAFETY: GetCurrentProcess returns a valid pseudo-handle and the
        // output pointer is valid for one handle.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err("Windows local setup could not inspect the current owner".into());
        }
        // SAFETY: OpenProcessToken returned a newly owned handle.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut bytes = 0_u32;
        // SAFETY: the zero-length probe is the documented size query.
        unsafe {
            GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut bytes);
        }
        if !(size_of::<TOKEN_USER>() as u32..=64 * 1024).contains(&bytes) {
            return Err("Windows local setup could not inspect the current owner".into());
        }
        let words = (bytes as usize).div_ceil(size_of::<usize>());
        let mut storage = vec![0usize; words];
        // SAFETY: storage is aligned and large enough for the probed token
        // information; the token handle remains alive in this struct.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                storage.as_mut_ptr().cast(),
                bytes,
                &mut bytes,
            )
        } == 0
        {
            return Err("Windows local setup could not inspect the current owner".into());
        }
        Ok(Self {
            _token: token,
            storage,
        })
    }

    fn sid(&self) -> *mut core::ffi::c_void {
        // SAFETY: storage was filled by GetTokenInformation and remains alive.
        unsafe { (*(self.storage.as_ptr().cast::<TOKEN_USER>())).User.Sid }
    }

    fn sid_string(&self) -> Result<String, String> {
        let mut output = null_mut();
        // SAFETY: sid points into this live token-information buffer and the
        // API allocates the returned NUL-terminated string for LocalFree.
        if unsafe { ConvertSidToStringSidW(self.sid(), &mut output) } == 0 || output.is_null() {
            return Err("Windows local setup could not build the owner ACL".into());
        }
        let result = unsafe {
            let mut length = 0usize;
            while *output.add(length) != 0 {
                length += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(output, length))
        };
        // SAFETY: ConvertSidToStringSidW allocated this buffer with LocalAlloc.
        unsafe { LocalFree(output.cast()) };
        Ok(result)
    }
}

struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: ConvertStringSecurityDescriptorToSecurityDescriptorW
            // allocated this descriptor with LocalAlloc.
            unsafe { LocalFree(self.0.cast()) };
        }
    }
}

impl SecurityDescriptor {
    fn current_user_private() -> Result<Self, String> {
        let user = CurrentUser::open()?;
        let sid = user.sid_string()?;
        // The protected DACL prevents inherited access.  Explicit owner and
        // ACEs are checked again after publication, before the service starts.
        let text = format!("O:{sid}D:P(A;;FA;;;{sid})(A;;FA;;;SY)(A;;FA;;;BA)");
        let wide = wide(OsStr::new(&text));
        let mut descriptor = null_mut();
        // SAFETY: wide is NUL-terminated and the API owns the output until
        // SecurityDescriptor is dropped.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
            || descriptor.is_null()
        {
            return Err("Windows local setup could not create the owner ACL".into());
        }
        Ok(Self(descriptor))
    }

    fn attributes(&mut self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn normalized_path(path: &Path) -> String {
    let mut value = path.to_string_lossy().replace('/', "\\");
    if let Some(rest) = value.strip_prefix(r"\\?\") {
        value = rest.to_owned();
    }
    value.trim_end_matches(['\\', '/']).to_ascii_lowercase()
}

fn same_path(left: &Path, right: &Path) -> bool {
    normalized_path(left) == normalized_path(right)
}

/// First-run setup is intentionally limited to a local fixed drive. Existing
/// configured profiles are still reused by the normal validator and are not
/// subjected to this setup-only restriction.
fn validate_local_setup_root(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Windows local setup directory must be absolute".into());
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err("Windows local setup directory must be drive-rooted".into());
    };
    let drive = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        Prefix::UNC(_, _)
        | Prefix::VerbatimUNC(_, _)
        | Prefix::DeviceNS(_)
        | Prefix::Verbatim(_) => {
            return Err("Windows local setup refuses UNC or device paths".into());
        }
    };
    let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
    // A fixed volume check rejects mapped network roots and other remote
    // providers while accepting ordinary drive-letter and verbatim-drive paths.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Err("Windows local setup requires a fixed local drive".into());
    }
    Ok(())
}

fn failure(message: &'static str) -> String {
    let _ = unsafe { GetLastError() };
    message.into()
}

fn handle_basic(handle: &impl AsRawHandle) -> Result<FILE_BASIC_INFO, String> {
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: the handle is live and the output is an exact-size POD buffer.
    if unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileBasicInfo,
            (&mut info as *mut FILE_BASIC_INFO).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(failure(
            "Windows local setup could not inspect a filesystem entry",
        ));
    }
    Ok(info)
}

fn file_identity(handle: &impl AsRawHandle) -> Result<FileIdentity, String> {
    let mut info = FILE_ID_INFO::default();
    let class: FILE_INFO_BY_HANDLE_CLASS = FileIdInfo;
    // SAFETY: the handle is live and the output is an exact-size POD buffer.
    if unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            class,
            (&mut info as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(failure(
            "Windows local setup could not identify a filesystem entry",
        ));
    }
    Ok(FileIdentity {
        volume_serial: info.VolumeSerialNumber,
        file_id: info.FileId.Identifier,
    })
}

fn open_existing(path: &Path) -> Result<OwnedHandle, Option<String>> {
    let path = wide(path.as_os_str());
    // OPEN_REPARSE_POINT makes a junction itself observable instead of
    // silently resolving it. BACKUP_SEMANTICS permits directory handles.
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        let error = unsafe { GetLastError() };
        if error == ERROR_FILE_NOT_FOUND || error == ERROR_PATH_NOT_FOUND {
            return Err(None);
        }
        return Err(Some(
            "Windows local setup could not inspect the selected path".into(),
        ));
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let info = handle_basic(&handle).map_err(Some)?;
    if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Some(
            "Windows local setup refuses reparse-point paths".into(),
        ));
    }
    Ok(handle)
}

struct PinnedDirectories {
    _handles: Vec<OwnedHandle>,
}

fn open_directory_pinned(path: &Path) -> Result<OwnedHandle, String> {
    let path = wide(path.as_os_str());
    // Omitting FILE_SHARE_DELETE pins this directory name until publication is
    // complete. OPEN_REPARSE_POINT observes the directory itself rather than
    // following a junction or symlink.
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err("Windows local setup could not pin a directory ancestor".into());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let info = handle_basic(&handle)?;
    if info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err("Windows local setup path is not a directory".into());
    }
    if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("Windows local setup refuses reparse-point paths".into());
    }
    Ok(handle)
}

fn existing_directory(path: &Path) -> Result<bool, String> {
    match open_existing(path) {
        Ok(handle) => Ok(handle_basic(&handle)
            .map_err(|_| "Windows local setup could not inspect the selected path".to_owned())?
            .FileAttributes
            & FILE_ATTRIBUTE_DIRECTORY
            != 0),
        Err(None) => Ok(false),
        Err(Some(error)) => Err(error),
    }
}

fn ensure_no_reparse_directory(path: &Path) -> Result<(), String> {
    let handle = open_existing(path).map_err(|error| {
        error.unwrap_or_else(|| "Windows local setup directory is missing".into())
    })?;
    let info = handle_basic(&handle)?;
    if info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err("Windows local setup path is not a directory".into());
    }
    Ok(())
}

fn verify_private_acl(handle: &impl AsRawHandle) -> Result<(), String> {
    let user = CurrentUser::open()?;
    let mut owner = null_mut();
    let mut dacl = null_mut();
    let mut descriptor = SecurityDescriptor(null_mut());
    // SAFETY: output pointers are valid and the returned descriptor is held by
    // SecurityDescriptor until all ACL pointers have been inspected.
    let result = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor.0,
        )
    };
    if result != 0
        || owner.is_null()
        || dacl.is_null()
        || unsafe { IsValidSid(owner) == 0 || IsValidSid(user.sid()) == 0 || IsValidAcl(dacl) == 0 }
        || unsafe { windows_sys::Win32::Security::EqualSid(owner, user.sid()) == 0 }
    {
        return Err("Windows local setup file ownership is not private".into());
    }
    let mut control = 0_u16;
    let mut revision = 0_u32;
    // The SDDL uses D:P. Verify that the returned descriptor retained the
    // protected-DACL bit instead of relying only on the observed ACE list.
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0
        || control & SE_DACL_PRESENT == 0
        || control & SE_DACL_PROTECTED == 0
    {
        return Err("Windows local setup file ACL is not protected".into());
    }
    // Our descriptor has exactly the current-user, SYSTEM and Administrators
    // full-access ACEs. Reject inheritance, deny/callback/object ACEs, and any
    // unexpected principal instead of guessing about effective access.
    let acl = unsafe { &*dacl };
    if acl.AceCount != 3 {
        return Err("Windows local setup file ACL is not private".into());
    }
    let mut current_user_seen = false;
    let mut system_seen = false;
    let mut administrators_seen = false;
    for index in 0..u32::from(acl.AceCount) {
        let mut ace = null_mut();
        // SAFETY: index is bounded by the validated ACL count and GetAce fills
        // a pointer into the descriptor owned above.
        if unsafe { GetAce(dacl, index, &mut ace) } == 0 || ace.is_null() {
            return Err("Windows local setup file ACL is invalid".into());
        }
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        if header.AceType != ACE_ACCESS_ALLOWED || header.AceFlags & ACE_INHERITED != 0 {
            return Err("Windows local setup file ACL is not private".into());
        }
        if usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() {
            return Err("Windows local setup file ACL is invalid".into());
        }
        let allow = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        if allow.Mask != FILE_ALL_ACCESS {
            return Err("Windows local setup file ACL is not private".into());
        }
        let sid_start = (&raw const allow.SidStart).cast::<u8>();
        let sid_bytes = usize::from(header.AceSize) - 8;
        if sid_bytes < 8 || 8 + 4 * usize::from(unsafe { *sid_start.add(1) }) > sid_bytes {
            return Err("Windows local setup file ACL is invalid".into());
        }
        let sid = sid_start.cast_mut().cast();
        // SAFETY: the SID bounds were checked above and the descriptor remains live.
        let (is_user, is_system, is_administrators) = unsafe {
            (
                IsValidSid(sid) != 0
                    && windows_sys::Win32::Security::EqualSid(sid, user.sid()) != 0,
                IsValidSid(sid) != 0 && IsWellKnownSid(sid, WinLocalSystemSid) != 0,
                IsValidSid(sid) != 0 && IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0,
            )
        };
        if !(is_user || is_system || is_administrators) {
            return Err("Windows local setup file ACL is not private".into());
        }
        current_user_seen |= is_user;
        system_seen |= is_system;
        administrators_seen |= is_administrators;
    }
    if !(current_user_seen && system_seen && administrators_seen) {
        return Err("Windows local setup file ACL is incomplete".into());
    }
    Ok(())
}

fn create_private_directory(
    path: &Path,
    descriptor: &mut SecurityDescriptor,
) -> Result<PinnedDirectories, String> {
    validate_local_setup_root(path)?;
    let mut missing = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        match existing_directory(&current)? {
            true => {
                ensure_no_reparse_directory(&current)?;
                break;
            }
            false => {
                // A regular file or another non-directory object must never
                // be treated as a missing component.
                match open_existing(&current) {
                    Ok(_) => return Err("Windows local setup path is not a directory".into()),
                    Err(None) => {}
                    Err(Some(error)) => return Err(error),
                }
                missing.push(current.clone());
                let parent = current
                    .parent()
                    .filter(|parent| *parent != current)
                    .ok_or_else(|| "Windows local setup directory is unavailable".to_owned())?;
                current = parent.to_path_buf();
            }
        }
    }
    // Pin every existing ancestor from the volume root through the nearest
    // existing parent before creating any missing component. No directory in
    // the selected path can be renamed into a junction while setup publishes.
    let mut ancestors = Vec::new();
    let mut ancestor = current.clone();
    loop {
        ancestors.push(ancestor.clone());
        let Some(parent) = ancestor.parent() else {
            break;
        };
        if parent == ancestor {
            break;
        }
        ancestor = parent.to_path_buf();
    }
    ancestors.reverse();
    let mut pinned = ancestors
        .into_iter()
        .map(|ancestor| open_directory_pinned(&ancestor))
        .collect::<Result<Vec<_>, _>>()?;

    for directory in missing.into_iter().rev() {
        let wide = wide(directory.as_os_str());
        let mut attributes = descriptor.attributes();
        // SAFETY: wide and SECURITY_ATTRIBUTES remain live for the call.
        let was_created = if unsafe { CreateDirectoryW(wide.as_ptr(), &mut attributes) } == 0 {
            let error = unsafe { GetLastError() };
            if error != ERROR_ALREADY_EXISTS {
                return Err("Windows local setup directory could not be created".into());
            }
            false
        } else {
            true
        };
        let handle = open_directory_pinned(&directory)?;
        if was_created {
            verify_private_acl(&handle)?;
        }
        pinned.push(handle);
    }
    Ok(PinnedDirectories { _handles: pinned })
}

fn create_file_new(
    path: &Path,
    descriptor: &mut SecurityDescriptor,
) -> Result<File, (u32, String)> {
    let wide = wide(path.as_os_str());
    let mut attributes = descriptor.attributes();
    // SAFETY: all pointers refer to live, NUL-terminated buffers for this call.
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_WRITE | FILE_READ_ATTRIBUTES | READ_CONTROL | DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &mut attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_WRITE_THROUGH,
            null_mut(),
        )
    };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err((
            unsafe { GetLastError() },
            "Windows local setup file could not be created".into(),
        ));
    }
    // The raw handle is transferred exactly once to `File`; no intermediate
    // `OwnedHandle` is needed, so a failed write cannot double-close it.
    Ok(unsafe { File::from_raw_handle(raw) })
}

fn delete_on_handle(handle: &impl AsRawHandle) -> bool {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the handle was opened with DELETE access and the POD disposition
    // remains live for this call. No path is reopened or deleted here.
    unsafe {
        SetFileInformationByHandle(
            handle.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        ) != 0
    }
}

fn rename_handle(file: &impl AsRawHandle, target: &Path) -> Result<(), String> {
    if !target.is_absolute() {
        return Err("Windows local setup target must be absolute".into());
    }
    let name = wide(target.as_os_str());
    if name.len() <= 1 || name[..name.len() - 1].contains(&0) {
        return Err("Windows local setup target name is invalid".into());
    }
    // FileName is a flexible UTF-16 tail, not sizeof(struct) minus its last
    // member: the SDK structure may have padding after the first code unit.
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let name_bytes = (name.len() - 1) * size_of::<u16>();
    let bytes = offset + name_bytes + size_of::<u16>();
    let api_bytes = u32::try_from(bytes)
        .map_err(|_| "Windows local setup target name is invalid".to_owned())?;
    let mut storage = vec![0_u64; bytes.div_ceil(size_of::<u64>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: storage is aligned and contains the complete declared prefix
    // and NUL-terminated tail. The API's filename length excludes that NUL.
    unsafe {
        (*info).Anonymous.ReplaceIfExists = false;
        // Win32 takes a full DOS path with a null RootDirectory. The caller
        // holds non-delete-sharing pins on all target ancestors throughout.
        (*info).RootDirectory = null_mut();
        (*info).FileNameLength = name_bytes as u32;
        let tail = storage.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>();
        copy_nonoverlapping(name.as_ptr(), tail, name.len());
        if SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            storage.as_ptr().cast(),
            api_bytes,
        ) == 0
        {
            let error = GetLastError();
            return Err(format!(
                "Windows local setup file could not be published without replacement (Win32 {error})"
            ));
        }
    }
    Ok(())
}

fn temporary_path(directory: &Path, attempt: u32) -> PathBuf {
    directory.join(format!(
        ".relai-native-setup-{}-{attempt}.tmp",
        std::process::id()
    ))
}

fn create_exclusive_file(
    path: &Path,
    contents: &[u8],
    descriptor: &mut SecurityDescriptor,
) -> Result<CreatedFile, String> {
    let directory_path = path
        .parent()
        .ok_or_else(|| "Windows local setup file has no parent directory".to_owned())?;
    for attempt in 0..64_u32 {
        let temporary = temporary_path(directory_path, attempt);
        let mut file = match create_file_new(&temporary, descriptor) {
            Ok(file) => file,
            Err((ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS, _)) => continue,
            Err((_, error)) => return Err(error),
        };
        if file.write_all(contents).is_err() || file.sync_all().is_err() {
            // The handle still pins this exact temporary name. Delete while it
            // is open through an exact handle disposition. If disposition is
            // unavailable, leave the private temporary file for recovery.
            let deleted = delete_on_handle(&file);
            drop(file);
            return Err(if deleted {
                "Windows local setup file could not be persisted".into()
            } else {
                "Windows local setup file could not be persisted; private staging was retained"
                    .into()
            });
        }
        let temporary_handle = match file.try_clone() {
            Ok(handle) => handle,
            Err(_) => {
                let deleted = delete_on_handle(&file);
                drop(file);
                return Err(if deleted {
                    "Windows local setup file could not be identified".into()
                } else {
                    "Windows local setup file could not be identified; private staging was retained"
                        .into()
                });
            }
        };
        let identity = match file_identity(&temporary_handle) {
            Ok(identity) => identity,
            Err(error) => {
                drop(temporary_handle);
                let deleted = delete_on_handle(&file);
                drop(file);
                return Err(if deleted {
                    error
                } else {
                    format!("{error}; private staging was retained")
                });
            }
        };
        if let Err(error) = verify_private_acl(&temporary_handle) {
            drop(temporary_handle);
            let deleted = delete_on_handle(&file);
            drop(file);
            return Err(if deleted {
                error
            } else {
                format!("{error}; private staging was retained")
            });
        }
        drop(temporary_handle);
        if let Err(error) = rename_handle(&file, path) {
            let deleted = delete_on_handle(&file);
            drop(file);
            return Err(if deleted {
                error
            } else {
                format!("{error}; private staging was retained")
            });
        }
        let created = CreatedFile {
            path: path.to_path_buf(),
            identity,
        };
        let info = handle_basic(&file)?;
        if info.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0
            || file_identity(&file)? != created.identity
        {
            return Err("Windows local setup file identity changed".into());
        }
        verify_private_acl(&file)?;
        return Ok(created);
    }
    Err("Windows local setup file staging is busy".into())
}

fn token_bytes() -> Result<[u8; 32], String> {
    let mut bytes = [0_u8; 32];
    // SAFETY: bytes is valid writable storage and the system-preferred RNG
    // requires no algorithm handle.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err("Windows local setup could not generate local credentials".into());
    }
    Ok(bytes)
}

fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut index = 0;
    while index + 3 <= bytes.len() {
        let chunk = (u32::from(bytes[index]) << 16)
            | (u32::from(bytes[index + 1]) << 8)
            | u32::from(bytes[index + 2]);
        output.push(ALPHABET[((chunk >> 18) & 63) as usize] as char);
        output.push(ALPHABET[((chunk >> 12) & 63) as usize] as char);
        output.push(ALPHABET[((chunk >> 6) & 63) as usize] as char);
        output.push(ALPHABET[(chunk & 63) as usize] as char);
        index += 3;
    }
    match bytes.len() - index {
        1 => {
            let chunk = u32::from(bytes[index]) << 16;
            output.push(ALPHABET[((chunk >> 18) & 63) as usize] as char);
            output.push(ALPHABET[((chunk >> 12) & 63) as usize] as char);
        }
        2 => {
            let chunk = (u32::from(bytes[index]) << 16) | (u32::from(bytes[index + 1]) << 8);
            output.push(ALPHABET[((chunk >> 18) & 63) as usize] as char);
            output.push(ALPHABET[((chunk >> 12) & 63) as usize] as char);
            output.push(ALPHABET[((chunk >> 6) & 63) as usize] as char);
        }
        _ => {}
    }
    output
}

pub(crate) fn initialize(config_path: &Path, state_dir: &Path) -> Result<SetupReceipt, String> {
    validate_local_setup_root(state_dir)?;
    let state_config = state_dir.join("config.json");
    if config_path.to_str().is_none() || !same_path(config_path, &state_config) {
        return Err("Windows local setup requires config.json beside the local credentials".into());
    }
    let mut descriptor = SecurityDescriptor::current_user_private()?;
    // Existing parent directories are pinned and never modified. Newly-created
    // components receive the protected descriptor at creation time and are
    // added to the same pin set through publication.
    let pinned = create_private_directory(state_dir, &mut descriptor)?;
    let targets = [
        state_config.clone(),
        state_config.with_extension("json.bak"),
        state_dir.join(".env"),
        state_dir.join(".env.bak"),
        state_dir.join("connection.json"),
        state_dir.join("connection.json.bak"),
    ];
    for target in &targets {
        match open_existing(target) {
            Ok(_) => return Err("Windows local setup already has saved state".into()),
            Err(None) => {}
            Err(Some(error)) => return Err(error),
        }
    }
    let mut random = token_bytes()?;
    let mut token = base64_url(&random);
    random.zeroize();
    let mut credentials = format!(
        "# Rel.AI MCP local launch secrets.\n# Keep this file private. It is generated by the Rel.AI MCP desktop app.\nREL_AI_MCP_PORT=3333\nREL_AI_MCP_TOKEN=\"{token}\"\nREL_AI_MCP_LOCAL_ONLY=1\n"
    )
    .into_bytes();
    token.zeroize();

    let result = (|| {
        let state_text = state_dir
            .to_str()
            .ok_or_else(|| "Windows local setup state path is not Unicode".to_owned())?;
        let config = relai_config_domain::config::normalize(
            &json!({"stateDir": state_text}),
            state_dir,
            state_dir,
        )
        .map_err(|_| "Windows local setup could not build the default configuration".to_owned())?;
        let config_bytes = serde_json::to_vec_pretty(&config).map_err(|_| {
            "Windows local setup could not encode the default configuration".to_owned()
        })?;
        let config_file = create_exclusive_file(&state_config, &config_bytes, &mut descriptor)?;
        let credentials_file =
            create_exclusive_file(&state_dir.join(".env"), &credentials, &mut descriptor)?;
        Ok(SetupReceipt {
            config: config_file,
            credentials: credentials_file,
            _pinned: pinned,
        })
    })();
    // Never roll back a published config or credential based only on a later
    // error. A second process may have observed it, and the identity receipt is
    // deliberately private to this successful call. Leaving a verified partial
    // pair is safer than unlinking a path whose ownership cannot be proven.
    credentials.zeroize();
    result
}

pub(crate) fn verify_initial_files(receipt: &SetupReceipt) -> Result<(), String> {
    for file in [&receipt.config, &receipt.credentials] {
        let handle = open_existing(&file.path)
            .map_err(|error| error.unwrap_or_else(|| "Windows local setup state changed".into()))?;
        if file_identity(&handle)? != file.identity {
            return Err("Windows local setup state changed".into());
        }
        verify_private_acl(&handle)?;
    }
    Ok(())
}

pub(crate) fn write_connection_profile(receipt: &SetupReceipt, port: u16) -> Result<(), String> {
    let config_path = &receipt.config.path;
    let state_dir = receipt
        .credentials
        .path
        .parent()
        .ok_or_else(|| "Windows local setup credentials have no parent directory".to_owned())?;
    let mut descriptor = SecurityDescriptor::current_user_private()?;
    let target = state_dir.join("connection.json");
    let backup = state_dir.join("connection.json.bak");
    for candidate in [&target, &backup] {
        match open_existing(candidate) {
            Ok(_) => return Err("Windows local setup connector profile already exists".into()),
            Err(None) => {}
            Err(Some(error)) => return Err(error),
        }
    }
    let mut contents = serde_json::to_vec_pretty(&json!({
        "host": "127.0.0.1",
        "port": port,
        "tunnelId": "",
        "tunnelProvider": "openai-secure-mcp",
        "configPath": config_path.to_string_lossy(),
    }))
    .map_err(|_| "Windows local setup connector profile could not be encoded".to_owned())?;
    contents.push(b'\n');
    let _ = create_exclusive_file(&target, &contents, &mut descriptor)?;
    contents.zeroize();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{base64_url, initialize, verify_initial_files, write_connection_profile};

    #[test]
    fn fresh_work_stage_has_only_pinned_schema_and_empty_lifetime() {
        super::fresh_work_stage::tests::fresh_work_stage_has_only_pinned_schema_and_empty_lifetime(
        );
    }

    #[test]
    fn fresh_work_stage_refuses_orphan_and_racing_creator() {
        super::fresh_work_stage::tests::fresh_work_stage_refuses_orphan_and_racing_creator();
    }

    #[test]
    fn publishes_private_sibling_files_without_replacing_them() {
        let fixture = tempfile::tempdir().unwrap();
        let state = fixture.path().join(".rel-ai-mcp");
        let config = state.join("config.json");
        let credentials = state.join(".env");
        let connection = state.join("connection.json");
        let receipt = initialize(&config, &state).unwrap();
        verify_initial_files(&receipt).unwrap();
        let config_before = std::fs::read(&config).unwrap();
        let credentials_before = std::fs::read(&credentials).unwrap();
        assert!(!connection.exists());
        assert!(initialize(&config, &state).is_err());
        assert_eq!(std::fs::read(&config).unwrap(), config_before);
        // Do not include any secret-bearing bytes in assertion output.
        assert!(std::fs::read(&credentials).unwrap() == credentials_before);
        write_connection_profile(&receipt, 3333).unwrap();
        let profile_before = std::fs::read(&connection).unwrap();
        assert!(write_connection_profile(&receipt, 3334).is_err());
        assert_eq!(std::fs::read(&connection).unwrap(), profile_before);
        verify_initial_files(&receipt).unwrap();
    }

    #[test]
    fn portable_restart_holds_the_same_readable_inputs_through_service_start() {
        use relai_config_domain::ConfigLocation;
        use std::fs::{self, OpenOptions};

        let fixture = tempfile::tempdir().unwrap();
        // The runner determines TEMP's spelling. Select the canonical spelling
        // of the disposable fixture before creating config or credentials, not
        // a different state directory through a junction or a redirected drive.
        let pin_fixture_ancestors = |path: &std::path::Path| {
            super::validate_local_setup_root(path).unwrap();
            let mut ancestors = path.ancestors().collect::<Vec<_>>();
            ancestors.reverse();
            ancestors
                .into_iter()
                .map(super::open_directory_pinned)
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let original_ancestors = pin_fixture_ancestors(fixture.path());
        let home = fixture.path().canonicalize().unwrap();
        let canonical_ancestors = pin_fixture_ancestors(&home);
        let identities = |ancestors: &[std::os::windows::io::OwnedHandle]| {
            ancestors
                .iter()
                .map(super::file_identity)
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        assert!(identities(&original_ancestors) == identities(&canonical_ancestors));

        let state = home.join(".rel-ai-mcp");
        let source = ConfigLocation::from_parts(home.clone(), home, None, None).unwrap();
        let receipt = initialize(source.absolute_path(), &state).unwrap();
        write_connection_profile(&receipt, 3333).unwrap();
        drop(receipt);
        let original = source.windows_portable_restart_epoch().unwrap();
        let launcher = source.hold_windows_portable_restart_epoch().unwrap();
        let successor = source.hold_windows_portable_restart_epoch().unwrap();
        assert!(launcher.epoch() == original && successor.epoch() == original);
        drop(launcher);
        let supplied_state = fixture.path().join(".rel-ai-mcp");
        if !super::same_path(&supplied_state, &state) {
            // When TEMP uses an alternate spelling, keep the unchanged
            // production rule; only the fixture selects the canonical path.
            assert_eq!(
                relai_mcp::desktop_service::validate_saved_auth(&supplied_state).unwrap_err(),
                "HTTP service state directory is redirected"
            );
        }
        relai_mcp::desktop_service::validate_saved_auth(&state).unwrap();
        let names = ["config.json", ".env", "connection.json"];
        for name in names {
            let path = state.join(name);
            assert!(!fs::read(&path).unwrap().is_empty());
            assert!(OpenOptions::new().write(true).open(&path).is_err());
            assert!(fs::rename(&path, state.join("held")).is_err());
        }
        successor.verify(&source).unwrap();
        drop(successor);
        let mut descriptor = super::SecurityDescriptor::current_user_private().unwrap();
        for name in names {
            let path = state.join(name);
            let writer = OpenOptions::new().write(true).open(&path).unwrap();
            assert!(source.hold_windows_portable_restart_epoch().is_err());
            drop(writer);
            let previous = source.windows_portable_restart_epoch().unwrap();
            let old = state.join(format!("{name}.old"));
            fs::rename(&path, &old).unwrap();
            super::create_exclusive_file(&path, &fs::read(&old).unwrap(), &mut descriptor).unwrap();
            assert!(source.windows_portable_restart_epoch().unwrap() != previous);
        }
    }

    #[test]
    fn setup_token_encoding_matches_the_existing_32_byte_contract() {
        let token = base64_url(&[0x5a; 32]);
        assert_eq!(token.len(), 43);
        assert!(
            token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        );
    }

    #[test]
    fn setup_token_encoding_is_unpadded() {
        assert_eq!(base64_url(&[0xff]), "_w");
        assert_eq!(base64_url(&[0xff, 0xee]), "_-4");
    }
}
