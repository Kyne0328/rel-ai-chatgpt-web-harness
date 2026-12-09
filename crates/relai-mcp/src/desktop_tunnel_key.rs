//! Private Windows desktop child-pipe contract, independent of MCP. No path,
//! executable choice, arbitrary DPAPI decrypt, user interface, or output log.
//! Existing profile and exact connection slot are authenticated under the
//! current OS user's DPAPI key. No machine-wide DPAPI protection flag.
#[cfg(feature = "desktop-tunnel-vault")]
use std::io::{Read, Write};
use std::{ptr, slice};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

const APP: &[u8] = b"com.relai.mcp:desktop-tunnel-runtime-key:v2\0";
pub(super) const MAX_SEAL: usize = 32 * 1024;
#[cfg(feature = "desktop-tunnel-vault")]
const MAX_KEY: usize = 4 * 4096;

pub(super) fn key(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    (12..=4096).contains(&text.encode_utf16().count())
        && text.chars().all(|c| {
            !c.is_ascii_control()
                && !matches!(
                    c,
                    ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
                        ..='\u{200a}'
                            | '\u{2028}'
                            | '\u{2029}'
                            | '\u{202f}'
                            | '\u{205f}'
                            | '\u{3000}'
                            | '\u{feff}'
                )
        })
}
pub(super) fn slot(bytes: &[u8]) -> bool {
    bytes.is_empty()
        || bytes.strip_prefix(b"tunnel_").is_some_and(|s| {
            (8..=200).contains(&s.len())
                && s.iter()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}
pub(super) fn binding(profile: &[u8], slot: &[u8]) -> Vec<u8> {
    let mut out = APP.to_vec();
    out.extend_from_slice(profile);
    out.push(slot.len() as u8);
    out.extend_from_slice(slot);
    out
}
fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: b.len() as u32,
        pbData: b.as_ptr().cast_mut(),
    }
}

pub(super) fn dpapi(
    protect: bool,
    entropy: &[u8],
    input: &[u8],
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, ()> {
    if input.is_empty() || input.len() > limit {
        return Err(());
    }
    let (data, context) = (blob(input), blob(entropy));
    let mut out = CRYPT_INTEGER_BLOB::default();
    // Synchronous OS calls keep these bounded slices live, UI forbidden;
    // on success DPAPI owns the output allocation until LocalFree below.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &data,
                ptr::null(),
                &context,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &data,
                ptr::null_mut(),
                &context,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return Err(());
    }
    let bytes = unsafe { slice::from_raw_parts_mut(out.pbData, out.cbData as usize) };
    let result = if bytes.is_empty() || bytes.len() > limit {
        Err(())
    } else {
        Ok(Zeroizing::new(bytes.to_vec()))
    };
    bytes.zeroize();
    unsafe { LocalFree(out.pbData.cast()) };
    result
}
pub(super) fn protect(scope: &[u8], key_bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, ()> {
    if !key(key_bytes) {
        return Err(());
    }
    let mut plain = Zeroizing::new(Vec::with_capacity(scope.len() + key_bytes.len()));
    plain.extend_from_slice(scope);
    plain.extend_from_slice(key_bytes);
    dpapi(true, scope, &plain, MAX_SEAL)
}
pub(super) fn open(scope: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, ()> {
    let plain = dpapi(false, scope, sealed, MAX_SEAL)?;
    let key_bytes = plain.strip_prefix(scope).ok_or(())?;
    if !key(key_bytes) {
        return Err(());
    }
    Ok(Zeroizing::new(key_bytes.to_vec()))
}
#[cfg(feature = "desktop-tunnel-vault")]
fn execute(frame: &[u8]) -> Result<Zeroizing<Vec<u8>>, ()> {
    if frame.len() < 43 || &frame[..4] != b"RVK2" {
        return Err(());
    }
    let op = frame[4];
    let profile = &frame[5..37];
    let n = frame[37] as usize;
    let m = frame[38] as usize;
    let len = u32::from_le_bytes(frame[39..43].try_into().unwrap()) as usize;
    if profile.iter().all(|b| *b == 0)
        || !(1..=MAX_SEAL).contains(&len)
        || frame.len() != 43 + n + m + len
    {
        return Err(());
    }
    let old = &frame[43..43 + n];
    let new = &frame[43 + n..43 + n + m];
    let data = &frame[43 + n + m..];
    if !slot(old) || !slot(new) || (op != 3 && m != 0) {
        return Err(());
    }
    let scope = binding(profile, old);
    match op {
        1 if len <= MAX_KEY => protect(&scope, data),
        2 => open(&scope, data),
        // A user renaming or promoting an additional tunnel transfers only that record.
        // An empty destination denotes the primary slot.
        3 if !old.is_empty() && old != new => protect(&binding(profile, new), &open(&scope, data)?),
        _ => Err(()),
    }
}
#[cfg(feature = "desktop-tunnel-vault")]
pub fn serve() -> Result<(), ()> {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
        System::Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
    };
    // Refuse terminals and redirected files. Only pipes explicitly provided by
    // the private parent transport carry the key, never argv/env/disk/logs.
    for std in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE] {
        let handle = unsafe { GetStdHandle(std) };
        if handle.is_null()
            || handle == INVALID_HANDLE_VALUE
            || unsafe { GetFileType(handle) } != FILE_TYPE_PIPE
        {
            return Err(());
        }
    }
    let mut input = Zeroizing::new(Vec::with_capacity(MAX_SEAL + 512));
    std::io::stdin()
        .lock()
        .take((MAX_SEAL + 512) as u64)
        .read_to_end(&mut input)
        .map_err(|_| ())?;
    if input.len() >= MAX_SEAL + 512 {
        return Err(());
    }
    let out = execute(&input)?;
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(b"RVK2")
        .and_then(|_| stdout.write_all(&[input[4]]))
        .and_then(|_| stdout.write_all(&(out.len() as u32).to_le_bytes()))
        .and_then(|_| stdout.write_all(&out))
        .and_then(|_| stdout.flush())
        .map_err(|_| ())
}
