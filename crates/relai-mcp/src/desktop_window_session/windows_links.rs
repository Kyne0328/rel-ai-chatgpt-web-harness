//! Stable Rust does not expose the Windows link count on an opened file yet.
use std::{ffi::c_void, fs::File, io, os::windows::io::AsRawHandle};

#[repr(C)]
#[derive(Default)]
struct FileStandardInfo {
    allocation_size: i64,
    end_of_file: i64,
    number_of_links: u32,
    delete_pending: u8,
    directory: u8,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(
        handle: *mut c_void,
        class: i32,
        info: *mut c_void,
        bytes: u32,
    ) -> i32;
}
pub(super) fn single_file(file: &File) -> io::Result<bool> {
    let mut info = FileStandardInfo::default();
    // SAFETY: class 1 expects FILE_STANDARD_INFO; the handle remains live and the
    // C-layout output buffer matches its size, alignment and field widths.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            1,
            (&mut info as *mut FileStandardInfo).cast(),
            size_of::<FileStandardInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.number_of_links == 1 && info.delete_pending == 0 && info.directory == 0)
}
