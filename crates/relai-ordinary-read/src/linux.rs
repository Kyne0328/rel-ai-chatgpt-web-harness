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

/// Read a complete small ordinary text file from an already-authorized
/// descriptor. The same observation that pins the descriptor identity limits
/// the bytes read to the requested budget. A larger file refuses without a
/// prefix or receipt; this operation has no line-range field.
pub fn read_complete(file: &File, max_bytes: usize) -> Result<Receipt, ReadError> {
    read_observed(file, None, None, max_bytes, max_bytes.min(MAX_REPLY_BYTES))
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
    {
        return Err(ReadError::InvalidWindow);
    }
    read_observed(
        file,
        Some(start_line),
        Some(end_line),
        max_bytes,
        MAX_FILE_BYTES,
    )
}

fn read_observed(
    file: &File,
    start: Option<u64>,
    end: Option<u64>,
    max_bytes: usize,
    file_limit: usize,
) -> Result<Receipt, ReadError> {
    if !(MIN_REPLY_BYTES..=MAX_REPLY_BYTES).contains(&max_bytes) {
        return Err(ReadError::InvalidWindow);
    }

    with_observed_bytes(file, file_limit, |bytes| {
        render_bytes(&bytes, start, end, max_bytes)
    })
}

/// Already-admitted regular-file bytes for the canonical batch action. This
/// neither opens a path nor widens the physical cap. Positional reads do not
/// consume the owner's cursor. A changed file yields no bytes.
pub fn read_descriptor_bytes(file: &File, file_limit: usize) -> Result<Vec<u8>, ReadError> {
    with_observed_bytes(file, file_limit.min(MAX_FILE_BYTES), Ok)
}

fn with_observed_bytes<T>(
    file: &File,
    file_limit: usize,
    consume: impl FnOnce(Vec<u8>) -> Result<T, ReadError>,
) -> Result<T, ReadError> {
    // SAFETY: File owns the descriptor for the duration of this borrow.
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 || flags & libc::O_ACCMODE != libc::O_RDONLY || flags & libc::O_PATH != 0 {
        return Err(ReadError::Unavailable);
    }
    let before = file.metadata().map_err(|_| ReadError::Unavailable)?;
    if !before.is_file() || before.nlink() != 1 || before.len() > file_limit as u64 {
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
    let observed = consume(bytes)?;
    let after = file.metadata().map_err(|_| ReadError::Unavailable)?;
    if stamp(&before) != stamp(&after) {
        return Err(ReadError::Unavailable);
    }
    Ok(observed)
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
    fn full_selection_keeps_legacy_text_bytes_whole_hash_and_no_range() {
        let h = tempfile::tempdir().unwrap();
        let p = h.path().join("ordinary.txt");
        let text = "\u{feff}α\r\nline 🐝\nTAIL\u{fffd}";
        fs::write(&p, text.as_bytes()).unwrap();
        let mut file = File::open(&p).unwrap();
        file.seek(SeekFrom::Start(7)).unwrap();
        let got = read_complete(&file, MIN_REPLY_BYTES).unwrap();
        assert_eq!(got.content, text);
        assert_eq!((got.bytes, got.returned_bytes, got.line_count), (24, 24, 3));
        assert_eq!(
            got.sha256,
            "552394d29fab346589223a94c71ae57955bcc77f14e1767345840e4f64ae0756"
        );
        assert!(!got.truncated);
        assert_eq!(got.line_range, None);
        assert_eq!(file.stream_position().unwrap(), 7);
        fs::write(&p, b"").unwrap();
        let empty = read_complete(&file, MIN_REPLY_BYTES).unwrap();
        assert_eq!(
            (empty.bytes, empty.returned_bytes, empty.line_count),
            (0, 0, 0)
        );
        assert_eq!(
            empty.sha256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(empty.line_range, None);
        assert!(!empty.truncated);
    }

    #[test]
    fn complete_read_uses_the_same_observed_length_to_enforce_the_physical_cap() {
        let h = tempfile::tempdir().unwrap();
        let p = h.path().join("ordinary.txt");
        let text = format!("{}\u{fffd}🐝TAIL", "a\n".repeat(497));
        fs::write(&p, text.as_bytes()).unwrap();
        let file = File::open(&p).unwrap();
        assert_eq!(
            read_complete(&file, MIN_REPLY_BYTES),
            Err(ReadError::Unavailable)
        );
        let got = read_complete(&file, text.len()).unwrap();
        assert_eq!(got.content, text);
        assert_eq!(
            (got.bytes, got.returned_bytes, got.line_count),
            (1005, 1005, 498)
        );
        assert_eq!(
            got.sha256,
            "7e23fda183783a922ec54262aa6b7749a36cbc526e6515eac207ca99ee3bf4d9"
        );
        assert!(!got.truncated);
        assert_eq!(got.line_range, None);
        assert_eq!(
            read_window(&file, 1, 498, MIN_REPLY_BYTES),
            Err(ReadError::InvalidWindow)
        );

        // Even invalid text beyond the full-read limit gets a size refusal,
        // never a text receipt. The window entry keeps its earlier size cap.
        fs::write(&p, vec![0xff; MAX_REPLY_BYTES + 1]).unwrap();
        assert_eq!(
            read_complete(&file, MAX_REPLY_BYTES),
            Err(ReadError::Unavailable)
        );
        assert_eq!(
            read_window(&file, 1, 1, MAX_REPLY_BYTES),
            Err(ReadError::NonText)
        );
        fs::write(&p, vec![b'a'; MAX_REPLY_BYTES]).unwrap();
        let boundary = read_complete(&file, MAX_REPLY_BYTES).unwrap();
        assert_eq!(boundary.returned_bytes, MAX_REPLY_BYTES);
        assert!(!boundary.truncated);
    }

    #[test]
    fn full_selection_refuses_bad_text_large_files_and_invalid_caps() {
        let h = tempfile::tempdir().unwrap();
        let p = h.path().join("ordinary.txt");
        fs::write(&p, [0xff]).unwrap();
        let file = File::open(&p).unwrap();
        assert_eq!(
            read_complete(&file, MIN_REPLY_BYTES),
            Err(ReadError::NonText)
        );
        fs::write(&p, b"visible\0private").unwrap();
        assert_eq!(
            read_complete(&file, MIN_REPLY_BYTES),
            Err(ReadError::NonText)
        );
        assert_eq!(
            read_complete(&file, MIN_REPLY_BYTES - 1),
            Err(ReadError::InvalidWindow)
        );
        assert_eq!(
            read_complete(&file, MAX_REPLY_BYTES + 1),
            Err(ReadError::InvalidWindow)
        );
        fs::write(&p, vec![b'x'; MAX_FILE_BYTES + 1]).unwrap();
        assert_eq!(
            read_complete(&file, MIN_REPLY_BYTES),
            Err(ReadError::Unavailable)
        );
        let writable = OpenOptions::new().read(true).write(true).open(&p).unwrap();
        assert_eq!(
            read_complete(&writable, MIN_REPLY_BYTES),
            Err(ReadError::Unavailable)
        );
    }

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
