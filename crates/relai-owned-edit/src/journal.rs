//! Durable truthful journal for the private one-shot edit lane. Not the
//! released stateDir journal, SQLite task history, or an undo checkpoint.
#![cfg(target_os = "linux")]

use rustix::fs::{Mode, OFlags, openat};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
};

type R<T> = Result<T, ()>;

fn id(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn meta(f: &File) -> R<Metadata> {
    f.metadata().map_err(|_| ())
}
fn allowed(m: &Metadata) -> bool {
    // SAFETY: reads process effective uid.
    m.is_dir() && m.mode() & 0o7777 == 0o700 && m.uid() == unsafe { libc::geteuid() }
}
const OPEN_DIR: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW);

fn parent(f: &File) -> R<Metadata> {
    meta(&File::from(
        openat(f, "..", OPEN_DIR, Mode::empty()).map_err(|_| ())?,
    ))
}

fn hex(src: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(src.len() * 2);
    for n in src {
        out.push(H[(n >> 4) as usize] as char);
        out.push(H[(n & 15) as usize] as char);
    }
    out
}

pub struct ReceiptSink {
    dir: File,
    pin: (u64, u64),
    sibling_parent: (u64, u64),
    approved_root: (u64, u64),
}

pub struct ApplyRecord<'a> {
    pub op: &'a str,
    pub workspace: &'a str,
    pub leaf: &'a str,
    pub direction: &'a str,
    pub old: [u8; 32],
    pub new: [u8; 32],
    pub bytes: usize,
}

pub struct DurableApply {
    pub(crate) sha256: String,
    op: String,
    workspace: String,
    leaf: String,
    old: [u8; 32],
    new: [u8; 32],
    bytes: usize,
}

impl DurableApply {
    /// A successful receipt cannot be reused to confirm another request.
    pub(crate) fn confirms(
        &self, op: &str, workspace: &str, leaf: &str, old: [u8; 32], new: [u8; 32], bytes: usize,
    ) -> bool {
        self.op == op
            && self.workspace == workspace
            && self.leaf == leaf
            && self.old == old
            && self.new == new
            && self.bytes == bytes
    }
}

impl ReceiptSink {
    pub fn bind(dir: File, root: &File) -> R<Self> {
        let dm = meta(&dir)?;
        let rm = meta(root)?;
        let parent_d = parent(&dir)?;
        let parent_r = parent(root)?;
        if !allowed(&dm)
            || !allowed(&rm)
            || !allowed(&parent_r)
            || id(&dm) == id(&rm)
            || id(&parent_d) != id(&parent_r)
            || dm.dev() != rm.dev()
            || rm.dev() != parent_r.dev()
        {
            return Err(());
        }
        Ok(Self {
            dir,
            pin: id(&dm),
            sibling_parent: id(&parent_r),
            approved_root: id(&rm),
        })
    }

    fn check(&self, root: &File) -> R<()> {
        let jm = meta(&self.dir)?;
        let rm = meta(root)?;
        let parent_r = parent(root)?;
        if allowed(&jm)
            && allowed(&rm)
            && allowed(&parent_r)
            && id(&jm) == self.pin
            && id(&rm) == self.approved_root
            && id(&parent_r) == self.sibling_parent
            && id(&parent(&self.dir)?) == self.sibling_parent
        {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn record(&self, root: &File, a: ApplyRecord<'_>) -> R<DurableApply> {
        self.check(root)?;
        let tail = a.op.strip_prefix("op_").ok_or(())?;
        if !(14..=29).contains(&tail.len())
            || !tail
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            || a.old == a.new
        {
            return Err(());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ())?
            .as_millis();
        let body: Value = json!({
          "schemaVersion":1,"id":a.op,"timestampUnixMs":now.to_string(),"workspace":a.workspace,
          "rootIdentity":{"device":self.approved_root.0,"inode":self.approved_root.1},
          "type":"replace","direction":a.direction,"ok":true,"paths":[a.leaf],
          "results":[{"path":a.leaf,"operation":"exactReplace","changed":true,
             "oldSha256":hex(&a.old),"newSha256":hex(&a.new),"verified":true,"bytes":a.bytes}],
        });
        let mut data = serde_json::to_vec(&body).map_err(|_| ())?;
        data.push(b'\n');
        if data.len() > 4096 {
            return Err(());
        }
        let slot = format!("{}.json", a.op);
        let created = openat(
            &self.dir,
            slot.as_str(),
            OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::CREATE | OFlags::EXCL,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| ())?;
        let mut file = File::from(created);
        let before = meta(&file)?;
        if !before.is_file() || before.mode() & 0o7777 != 0o600 || before.nlink() != 1 {
            return Err(());
        }
        file.write_all(&data)
            .and_then(|()| file.sync_all())
            .map_err(|_| ())?;
        self.check(root)?;
        let fresh = File::from(
            openat(
                &self.dir,
                slot.as_str(),
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(|_| ())?,
        );
        let observed = meta(&fresh)?;
        if !observed.is_file()
            || id(&observed) != id(&before)
            || observed.mode() & 0o7777 != 0o600
            || observed.nlink() != 1
            || observed.uid() != before.uid()
            || observed.len() != data.len() as u64
        {
            return Err(());
        }
        let mut actual = Vec::new();
        fresh.take(4097).read_to_end(&mut actual).map_err(|_| ())?;
        if actual != data {
            return Err(());
        }
        self.dir.sync_all().map_err(|_| ())?;
        self.check(root)?;
        let receipt_sha: [u8; 32] = Sha256::digest(&actual).into();
        Ok(DurableApply {
            sha256: hex(&receipt_sha),
            op: a.op.to_owned(),
            workspace: a.workspace.to_owned(),
            leaf: a.leaf.to_owned(),
            old: a.old,
            new: a.new,
            bytes: a.bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::DurableApply;

    #[test]
    fn a_durable_proof_confirms_only_its_exact_result() {
        let receipt = DurableApply {
            sha256: "fixture-receipt".into(),
            op: "op_fixture_0123456789ab".into(),
            workspace: "fixture".into(),
            leaf: "note.txt".into(),
            old: [1; 32],
            new: [2; 32],
            bytes: 42,
        };
        let binds = |op, workspace, leaf, old, new, bytes| {
            receipt.confirms(op, workspace, leaf, old, new, bytes)
        };
        let op = "op_fixture_0123456789ab";
        assert!(binds(op, "fixture", "note.txt", [1; 32], [2; 32], 42));
        assert!(!binds("op_other_0123456789ab", "fixture", "note.txt", [1; 32], [2; 32], 42));
        assert!(!binds(op, "other", "note.txt", [1; 32], [2; 32], 42));
        assert!(!binds(op, "fixture", "other.txt", [1; 32], [2; 32], 42));
        assert!(!binds(op, "fixture", "note.txt", [2; 32], [2; 32], 42));
        assert!(!binds(op, "fixture", "note.txt", [1; 32], [1; 32], 42));
        assert!(!binds(op, "fixture", "note.txt", [1; 32], [2; 32], 41));
    }
}
