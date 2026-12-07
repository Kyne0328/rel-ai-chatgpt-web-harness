use super::{
    MAX_FILE_BYTES, MAX_REPLY_BYTES, MAX_WINDOW_LINES, MIN_REPLY_BYTES, ReadError, Receipt,
    render_bytes, valid_range,
};
use std::{
    fs::{File, Metadata},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt},
    },
};

fn stamp(m: &Metadata) -> (u64, u64, u32, u64, u64, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.mode(),
        m.nlink(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

/// Read exactly one explicit line interval from an already-authorized file
/// descriptor. Authorization and the final path-to-descriptor identity check
/// still belong to the caller. Positional reads leave the shared file cursor
/// unchanged. Refusal yields no bytes, hash, or partial metadata.
pub fn read_window(
    file: &File,
    start_line: u64,
    end_line: u64,
    max_bytes: usize,
) -> Result<Receipt, ReadError> {
    if !valid_range(Some(start_line), Some(end_line))
        || end_line - start_line + 1 > MAX_WINDOW_LINES
        || !(MIN_REPLY_BYTES..=MAX_REPLY_BYTES).contains(&max_bytes)
    {
        return Err(ReadError::InvalidWindow);
    }

    // SAFETY: File owns the descriptor for the duration of this borrow.
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 || flags & libc::O_ACCMODE != libc::O_RDONLY || flags & libc::O_PATH != 0 {
        return Err(ReadError::Unavailable);
    }
    let before = file.metadata().map_err(|_| ReadError::Unavailable)?;
    if !before.is_file() || before.nlink() != 1 || before.len() > MAX_FILE_BYTES as u64 {
        return Err(ReadError::Unavailable);
    }
    let mut bytes = vec![0; before.len() as usize];
    let mut done = 0;
    while done < bytes.len() {
        match file.read_at(&mut bytes[done..], done as u64) {
            Ok(0) => return Err(ReadError::Unavailable),
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ReadError::Unavailable),
        }
    }
    let receipt = render_bytes(&bytes, Some(start_line), Some(end_line), max_bytes)?;
    let after = file.metadata().map_err(|_| ReadError::Unavailable)?;
    if stamp(&before) != stamp(&after) {
        return Err(ReadError::Unavailable);
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, OpenOptions},
        io::{Seek, SeekFrom},
        os::unix::fs::OpenOptionsExt,
    };

    #[test]
    fn reads_positionally_from_readonly_fd_and_caps_only_the_selected_window() {
        let h = tempfile::tempdir().unwrap();
        let p = h.path().join("ordinary.txt");
        let text = format!("hidden UTF-8 🐝\r\n{}\nnot selected", "a".repeat(1200));
        fs::write(&p, text.as_bytes()).unwrap();
        let mut f = File::open(&p).unwrap();
        f.seek(SeekFrom::Start(7)).unwrap();
        let got = read_window(&f, 2, 2, 1000).unwrap();
        assert_eq!(
            got,
            render_bytes(text.as_bytes(), Some(2), Some(2), 1000).unwrap()
        );
        assert_eq!(f.stream_position().unwrap(), 7);
        assert!(got.truncated);
        assert_eq!(got.content, "a".repeat(1000));
        assert_eq!(got.line_count, 3);
    }

    #[test]
    fn rejects_nonregular_nonreadable_writable_hardlinked_and_oversize_descriptors() {
        let h = tempfile::tempdir().unwrap();
        let p = h.path().join("ordinary.txt");
        fs::write(&p, b"data").unwrap();
        let writable = OpenOptions::new().read(true).write(true).open(&p).unwrap();
        let path_only = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(&p)
            .unwrap();
        for f in [File::open(h.path()).unwrap(), writable, path_only] {
            assert_eq!(read_window(&f, 1, 1, 1000), Err(ReadError::Unavailable));
        }
        let read_only = File::open(&p).unwrap();
        let another = h.path().join("another.txt");
        fs::hard_link(&p, &another).unwrap();
        assert_eq!(
            read_window(&read_only, 1, 1, 1000),
            Err(ReadError::Unavailable)
        );
        fs::remove_file(&another).unwrap();
        fs::write(&p, vec![b'a'; MAX_FILE_BYTES + 1]).unwrap();
        assert_eq!(
            read_window(&read_only, 1, 1, 1000),
            Err(ReadError::Unavailable)
        );
        assert_eq!(
            read_window(&read_only, 1, 257, 1000),
            Err(ReadError::InvalidWindow)
        );
        assert_eq!(
            read_window(&read_only, 1, 1, 999),
            Err(ReadError::InvalidWindow)
        );
        assert_eq!(
            read_window(&read_only, 1, 1, MAX_REPLY_BYTES + 1),
            Err(ReadError::InvalidWindow)
        );
    }
}
