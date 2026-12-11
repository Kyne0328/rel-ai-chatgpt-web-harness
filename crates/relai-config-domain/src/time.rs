use std::io;

pub fn epoch_millis() -> io::Result<u64> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    u64::try_from(ms).map_err(io::Error::other)
}

#[cfg(unix)]
pub fn iso_now() -> io::Result<String> {
    iso_from_epoch_millis(epoch_millis()?)
}

#[cfg(unix)]
pub fn iso_from_epoch_millis(millis: u64) -> io::Result<String> {
    let sec = libc::time_t::try_from(millis / 1000).map_err(io::Error::other)?;
    let mut out = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: gmtime_r receives valid input and writes out only on success.
    let tm = unsafe {
        if libc::gmtime_r(&sec, out.as_mut_ptr()).is_null() {
            return Err(io::Error::other("UTC timestamp unavailable."));
        }
        out.assume_init()
    };
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        millis % 1000
    ))
}

#[cfg(windows)]
pub fn iso_now() -> io::Result<String> {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetSystemTime};
    let mut now = SYSTEMTIME::default();
    // GetSystemTime fills the provided structure with the current UTC time.
    unsafe { GetSystemTime(&mut now) };
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds
    ))
}
