//! Local-only CLOSED CAPTURE helper: never run in the same process as any original
//! SQLite connection. SQLite's POSIX locks can be affected by closing other descriptors
//! for the same inode in the same process. The private fixture exercises a separate process.
#![deny(unsafe_op_in_unsafe_fn)]
use relai_analytics_summary::{ClosedExport, Snapshot};
use rusqlite::{Connection, OpenFlags, limits::Limit};
use rustix::fs::{AtFlags, Mode, OFlags, openat, statat};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    },
    time::{Duration, Instant},
};
use tempfile::TempDir;

const DB: &str = "durable-state.sqlite";
const WAL: &str = "durable-state.sqlite-wal";
const SHM: &str = "durable-state.sqlite-shm";
const JOURNAL: &str = "durable-state.sqlite-journal";
const DB_MAX: u64 = 8 * 1024 * 1024;
const WAL_MAX: u64 = 16 * 1024 * 1024;
const SHM_MAX: u64 = 256 * 1024;
const PIN: &str = "3dfc51fa964e426ec22c9307acac321953f5a2a10b9d13c725b904edec3da073";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unavailable;
type R<T> = Result<T, Unavailable>;
impl From<std::io::Error> for Unavailable {
    fn from(_: std::io::Error) -> Self {
        Unavailable
    }
}
impl From<rusqlite::Error> for Unavailable {
    fn from(_: rusqlite::Error) -> Self {
        Unavailable
    }
}
fn need(b: bool) -> R<()> {
    if b { Ok(()) } else { Err(Unavailable) }
}
#[derive(Debug, PartialEq, Eq)]
struct Id(u64, u64, u32, u32, u64, u64, i64, i64, i64, i64);
fn id(m: &Metadata) -> Id {
    Id(
        m.dev(),
        m.ino(),
        m.mode(),
        m.uid(),
        m.nlink(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}
fn absent(root: &File, leaf: &str) -> R<()> {
    need(matches!(
        statat(root, leaf, AtFlags::SYMLINK_NOFOLLOW),
        Err(rustix::io::Errno::NOENT)
    ))
}
fn leaf(root: &File, name: &str) -> R<File> {
    openat(
        root,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|_| Unavailable)
}
fn same(root: &File, name: &str, f: &File, stamp: &Id) -> R<()> {
    let st = statat(root, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| Unavailable)?;
    need(
        st.st_dev == stamp.0
            && st.st_ino == stamp.1
            && st.st_mode == stamp.2
            && id(&f.metadata()?) == *stamp,
    )
}
struct Held {
    f: File,
    id: Id,
}
impl Held {
    fn admit(f: File, min: u64, max: u64) -> R<Self> {
        let m = f.metadata()?;
        need(
            m.is_file()
                && m.uid() == rustix::process::geteuid().as_raw()
                && m.nlink() == 1
                && m.mode() & 0o077 == 0
                && (min..=max).contains(&m.len()),
        )?;
        Ok(Self { f, id: id(&m) })
    }
    fn bytes(&self) -> R<Vec<u8>> {
        let mut b = vec![0; self.id.5 as usize];
        self.f.read_exact_at(&mut b, 0)?;
        Ok(b)
    }
}
struct Shared<'a>(&'a File);
fn setlock(f: &File, lock: i16) -> R<()> {
    let spec = libc::flock {
        l_type: lock,
        l_whence: libc::SEEK_SET as _,
        l_start: 0,
        l_len: 0,
        l_pid: 0,
    };
    // Linux F_OFD_SETLK consumes this initialized struct synchronously. An OFD
    // read lock across the whole file conflicts with standard Unix SQLite's
    // write/recover/checkpoint/DMS byte-range write locks even in other processes.
    // No waiting and no disk writes; the helper owns these file descriptions.
    need(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_OFD_SETLK, &spec) } == 0)
}
impl<'a> Shared<'a> {
    fn new(f: &'a File) -> R<Self> {
        setlock(f, libc::F_RDLCK as _)?;
        Ok(Self(f))
    }
}
impl Drop for Shared<'_> {
    fn drop(&mut self) {
        let _ = setlock(self.0, libc::F_UNLCK as _);
    }
}
pub struct OwnedSource {
    root: File,
    rid: Id,
    main: Held,
    journal: Option<(Held, Held)>,
}
/// Trusted native owner supplies held directory and its independently owned main
/// file. This is not an identity matcher for user-provided paths, nor an ambient
/// profile locator. The source must be an authentic single-generation SQLite
/// directory on a local FS with standard Unix SQLite locking. No custom VFS,
/// network FS, concurrent non-SQLite mutation or unverified raw copies are admitted.
impl OwnedSource {
    pub fn from_owner(root: File, owner_main: File) -> R<Self> {
        let r = root.metadata()?;
        need(
            r.is_dir()
                && r.mode() & 0o777 == 0o700
                && r.uid() == rustix::process::geteuid().as_raw(),
        )?;
        let rid = id(&r);
        // The sole tested source FS is Linux EXT-family (0xef53); this explicitly
        // refuses unverified network/FUSE/overlay/other source locking semantics.
        need(rustix::fs::fstatfs(&root).map_err(|_| Unavailable)?.f_type == 0xef53)?;
        let expected_main = Held::admit(owner_main, 512, DB_MAX)?;
        // Use a separate OFD so capturing cannot alter locks already attached
        // to the owner's file description. No SQLite in this helper owns originals.
        let main = Held::admit(leaf(&root, DB)?, 512, DB_MAX)?;
        need(main.id == expected_main.id && main.id.0 == rid.0)?;
        same(&root, DB, &main.f, &main.id)?;
        absent(&root, JOURNAL)?;
        let mut h = [0u8; 100];
        main.f.read_exact_at(&mut h, 0)?;
        need(&h[0..16] == b"SQLite format 3\0")?;
        let journal = match &h[18..20] {
            [1, 1] => {
                absent(&root, WAL)?;
                absent(&root, SHM)?;
                None
            }
            [2, 2] => Some((
                Held::admit(leaf(&root, WAL)?, 32, WAL_MAX)?,
                Held::admit(leaf(&root, SHM)?, 32768, SHM_MAX)?,
            )),
            _ => return Err(Unavailable),
        };
        let s = Self {
            root,
            rid,
            main,
            journal,
        };
        s.unchanged()?;
        Ok(s)
    }
    fn unchanged(&self) -> R<()> {
        need(id(&self.root.metadata()?) == self.rid)?;
        same(&self.root, DB, &self.main.f, &self.main.id)?;
        absent(&self.root, JOURNAL)?;
        if let Some((w, s)) = &self.journal {
            need(w.id.0 == self.rid.0 && s.id.0 == self.rid.0)?;
            same(&self.root, WAL, &w.f, &w.id)?;
            same(&self.root, SHM, &s.f, &s.id)?;
        } else {
            absent(&self.root, WAL)?;
            absent(&self.root, SHM)?;
        }
        Ok(())
    }
    fn capture(&self) -> R<Capture> {
        self.unchanged()?;
        let main_lock = Shared::new(&self.main.f)?;
        let locks = if let Some((w, s)) = &self.journal {
            Some((Shared::new(&s.f)?, Shared::new(&w.f)?))
        } else {
            None
        };
        self.unchanged()?;
        let main = self.main.bytes()?;
        let page = pagesize(&main)?;
        let phys = main.len() / page;
        need(phys > 0 && main.len().is_multiple_of(page) && &main[..16] == b"SQLite format 3\0")?;
        let header_page_count = be(&main, 28) as usize;
        need(header_page_count > 0 && header_page_count <= phys)?;
        let wal_copy = if let Some((w, s)) = &self.journal {
            need(main[18..20] == [2, 2] && s.id.5.is_multiple_of(32768))?;
            let wal = w.bytes()?;
            let mut index = [0; 100];
            let mut backfill = [0; 4];
            // Do not copy SHM or its reserved lock bytes. The private copy regenerates its own index.
            s.f.read_exact_at(&mut index, 0)?;
            s.f.read_exact_at(&mut backfill, 128)?;
            let mut end = [0; 100];
            s.f.read_exact_at(&mut end, 0)?;
            need(end == index)?;
            Some((wal, index, u32::from_ne_bytes(backfill)))
        } else {
            need(main[18..20] == [1, 1] && header_page_count == phys)?;
            None
        };
        self.unchanged()?;
        drop(locks);
        drop(main_lock);
        // Once copied no validation, SQL or disk staging holds a source lock.
        let (wal, meta) = match wal_copy {
            Some((wal, idx, backfill)) => {
                let (frames, pages) = verify_wal(page, &wal, &idx, backfill)?;
                (Some(wal), Meta::Wal { frames, pages })
            }
            None => (None, Meta::Rollback { pages: phys as u32 }),
        };
        Ok(Capture { main, wal, meta })
    }
}
fn be(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes(b[off..off + 4].try_into().unwrap())
}
fn ne(b: &[u8], off: usize) -> u32 {
    u32::from_ne_bytes(b[off..off + 4].try_into().unwrap())
}
fn pagesize(main: &[u8]) -> R<usize> {
    let s = u16::from_be_bytes([main[16], main[17]]);
    let v = if s == 1 { 65536 } else { s as usize };
    need((512..=65536).contains(&v) && v.is_power_of_two())?;
    Ok(v)
}
fn checksum(mut a: [u32; 2], b: &[u8], big: bool) -> [u32; 2] {
    debug_assert!(b.len().is_multiple_of(8));
    for pair in b.chunks_exact(8) {
        let w = |part: &[u8]| {
            if big {
                u32::from_be_bytes(part.try_into().unwrap())
            } else {
                u32::from_le_bytes(part.try_into().unwrap())
            }
        };
        a[0] = a[0].wrapping_add(w(&pair[..4])).wrapping_add(a[1]);
        a[1] = a[1].wrapping_add(w(&pair[4..])).wrapping_add(a[0]);
    }
    a
}
fn verify_wal(page: usize, wal: &[u8], idx: &[u8; 100], backfill_attempt: u32) -> R<(u32, u32)> {
    need(wal.len() >= 32 + 24 + page && (wal.len() - 32).is_multiple_of(page + 24))?;
    let big = match be(wal, 0) {
        0x377f0682 => false,
        0x377f0683 => true,
        _ => return Err(Unavailable),
    };
    need(be(wal, 4) == 3007000 && be(wal, 8) == page as u32)?;
    let mut cs = checksum([0, 0], &wal[..24], big);
    need(cs == [be(wal, 24), be(wal, 28)])?;
    let salt = &wal[16..24];
    let frames = ((wal.len() - 32) / (page + 24)) as u32;
    // Strict no old tails, no incomplete/uncommitted frame or untrusted
    // truncation/repair. The selected end MUST agree with both live index copies.
    need(
        idx[..48] == idx[48..96]
            && ne(idx, 0) == 3007000
            && idx[12] == 1
            && idx[13] == u8::from(big),
    )?;
    let idx_page = u16::from_ne_bytes([idx[14], idx[15]]);
    need(
        (if idx_page == 1 {
            65536
        } else {
            idx_page as usize
        }) == page,
    )?;
    need(
        ne(idx, 16) == frames
            && &idx[32..40] == salt
            && checksum([0, 0], &idx[..40], cfg!(target_endian = "big"))
                == [ne(idx, 40), ne(idx, 44)],
    )?;
    need(ne(idx, 96) <= backfill_attempt && backfill_attempt <= frames)?;
    let max = (DB_MAX as usize / page) as u32;
    let mut pages = 0;
    for f in wal[32..].chunks_exact(page + 24) {
        let pg = be(f, 0);
        pages = be(f, 4);
        need(pg > 0 && pg <= max && pages <= max && &f[8..16] == salt)?;
        cs = checksum(cs, &f[..8], big);
        cs = checksum(cs, &f[24..], big);
        need(cs == [be(f, 16), be(f, 20)])?;
    }
    need(pages > 0 && pages == ne(idx, 20) && cs == [ne(idx, 24), ne(idx, 28)])?;
    Ok((frames, pages))
}
#[derive(Debug, Clone, Copy)]
pub enum Meta {
    Rollback { pages: u32 },
    Wal { frames: u32, pages: u32 },
}
struct Capture {
    main: Vec<u8>,
    wal: Option<Vec<u8>>,
    meta: Meta,
}
/// Opaque result, no filesystem path returned to a dashboard.
pub struct Captured {
    pub source: Meta,
    cap: ClosedExport,
    _scratch: TempDir,
}
impl Captured {
    /// Borrow the sealed stand-alone descriptor capability for multiple reads in
    /// the caller's single transaction. This never exposes a path or raw contents.
    pub fn closed_export(&self) -> &ClosedExport {
        &self.cap
    }
    pub fn read_month(&self, month: &str) -> Result<Snapshot, relai_analytics_summary::Error> {
        relai_analytics_summary::read(&self.cap, month)
    }
}
fn private_file(d: &TempDir, name: &str, b: &[u8]) -> R<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(d.path().join(name))?;
    f.write_all(b)?;
    Ok(())
}
fn hash_catalog(db: &Connection) -> R<()> {
    let mut q = db.prepare(
        "SELECT type,name,tbl_name,coalesce(sql,'') FROM sqlite_schema ORDER BY name LIMIT 257",
    )?;
    let mut rs = q.query([])?;
    let mut h = Sha256::new();
    let mut n = 0;
    while let Some(row) = rs.next()? {
        n += 1;
        need(n <= 256)?;
        for i in 0..4 {
            let v = row
                .get_ref(i)?
                .as_str()
                .map_err(|_| Unavailable)?
                .as_bytes();
            need(v.len() <= 16384)?;
            h.update((v.len() as u64).to_be_bytes());
            h.update(v);
        }
    }
    need(format!("{:x}", h.finalize()) == PIN)
}
pub fn produce(source: &OwnedSource) -> R<Captured> {
    // Locks are all released before the private SQLite operation or returning.
    // Original source is never opened by SQLite, migrated, checkpointed, or repaired.
    let Capture { main, wal, meta } = source.capture()?;
    let staged = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let out = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")?;
    private_file(&staged, DB, &main)?;
    drop(main);
    if let Some(bytes) = wal {
        private_file(&staged, WAL, &bytes)?
    }
    let con = Connection::open_with_flags(
        staged.path().join(DB),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    con.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY; PRAGMA busy_timeout=0;",
    )?;
    con.set_limit(Limit::SQLITE_LIMIT_LENGTH, DB_MAX as i32)?;
    let start = Instant::now();
    let mut n = 10_000u32;
    con.progress_handler(
        1000,
        Some(move || {
            n = n.saturating_sub(1);
            n == 0 || start.elapsed() > Duration::from_secs(4)
        }),
    );
    let pages: u32 = con.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    need(
        pages
            == match meta {
                Meta::Wal { pages, .. } | Meta::Rollback { pages } => pages,
            },
    )?;
    hash_catalog(&con)?;
    need(con.query_row("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0))? == "ok")?;
    let opath = out.path().join(DB);
    con.execute("VACUUM INTO ?1", [opath.to_str().ok_or(Unavailable)?])?;
    drop(con);
    // VACUUM INTO has produced an independent rollback-journal database.
    std::fs::set_permissions(&opath, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    let r = File::open(out.path())?;
    let f = leaf(&r, DB)?;
    let m = f.metadata()?;
    need(m.is_file() && (512..=DB_MAX).contains(&m.len()))?;
    let mut header = [0u8; 20];
    f.read_exact_at(&mut header, 0)?;
    need(&header[..16] == b"SQLite format 3\0" && header[18..20] == [1, 1])?;
    let mut digest = Sha256::new();
    let copied = std::io::copy(&mut (&f).take(DB_MAX + 1), &mut digest)?;
    need(copied == m.len())?;
    let cap = ClosedExport::admit(r, f, digest.finalize().into()).map_err(|_| Unavailable)?;
    // Do not require the original to stay frozen after the linearized capture:
    // subsequent commits are a distinct generation, not part of this receipt.
    Ok(Captured {
        source: meta,
        cap,
        _scratch: out,
    })
}
