//! Byte projection of an already-admitted installed-host artifact descriptor.
//! The caller owns namespace/principal policy, sealing claims, and MIME data.
//! No path, token, or credential enters these functions.
use crate::{ARTIFACT_UNAVAILABLE, descriptor_observation::Observation};
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{ErrorKind, Write},
    os::unix::fs::FileExt,
};
use subtle::ConstantTimeEq;

pub const MAX_ARTIFACT_DESCRIPTOR_BYTES: u64 = 4 * 1024 * 1024;
/// Only for a stable, readable descriptor that fails a well-formed issued
/// size/digest claim. Unstable observations never reveal what differed.
pub const ARTIFACT_STALE: &str = "Artifact no longer matches its issued claim.";

pub struct ArtifactDigest {
    pub bytes: u64,
    pub sha256: String,
}
pub struct ArtifactBlob {
    pub bytes: u64,
    pub sha256: String,
    pub base64: String,
}

/// Compute the issuance receipt without retaining or encoding the whole file.
pub fn inspect_artifact_descriptor(
    file: &File,
    expected_bytes: u64,
) -> Result<ArtifactDigest, &'static str> {
    inspect(file, expected_bytes, MAX_ARTIFACT_DESCRIPTOR_BYTES)
}

pub(super) fn inspect(
    file: &File,
    expected_bytes: u64,
    ceiling: u64,
) -> Result<ArtifactDigest, &'static str> {
    if expected_bytes > ceiling {
        return Err(ARTIFACT_UNAVAILABLE);
    }
    let observation = Observation::begin(file).ok_or(ARTIFACT_UNAVAILABLE)?;
    if observation.bytes() != expected_bytes {
        return Err(ARTIFACT_UNAVAILABLE);
    }
    let mut hash = Sha256::new();
    let mut offset = 0;
    let mut buf = [0u8; 16 * 1024];
    while offset < expected_bytes {
        let n = buf.len().min((expected_bytes - offset) as usize);
        file.read_exact_at(&mut buf[..n], offset)
            .map_err(|_| ARTIFACT_UNAVAILABLE)?;
        hash.update(&buf[..n]);
        offset += n as u64;
    }
    let sha256 = format!("{:x}", hash.finalize());
    if !ends_at(file, expected_bytes) || !observation.unchanged() {
        return Err(ARTIFACT_UNAVAILABLE);
    }
    Ok(ArtifactDigest {
        bytes: expected_bytes,
        sha256,
    })
}

/// Return RFC 4648 padded base64 only for exact bytes matching the supplied
/// receipt. Even stable mismatches return no contents or observed digest.
pub fn read_artifact_descriptor(
    file: &File,
    expected_bytes: u64,
    expected_sha256: &str,
) -> Result<ArtifactBlob, &'static str> {
    redeem(
        file,
        expected_bytes,
        expected_sha256,
        MAX_ARTIFACT_DESCRIPTOR_BYTES,
    )
}

pub(super) fn redeem(
    file: &File,
    expected_bytes: u64,
    expected_sha256: &str,
    ceiling: u64,
) -> Result<ArtifactBlob, &'static str> {
    if expected_bytes > ceiling
        || expected_sha256.len() != 64
        || !expected_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ARTIFACT_UNAVAILABLE);
    }
    let observation = Observation::begin(file).ok_or(ARTIFACT_UNAVAILABLE)?;
    if observation.bytes() != expected_bytes {
        // Even a file that has grown beyond our cap needs no read to report a
        // stable size mismatch. Never allocate according to the observed size.
        return Err(if observation.unchanged() {
            ARTIFACT_STALE
        } else {
            ARTIFACT_UNAVAILABLE
        });
    }
    // Encode while hashing into the one target buffer. A resource response
    // does not retain a second whole unencoded copy of the issued file.
    let encoded_length = usize::try_from(expected_bytes)
        .map_err(|_| ARTIFACT_UNAVAILABLE)?
        .div_ceil(3)
        .checked_mul(4)
        .ok_or(ARTIFACT_UNAVAILABLE)?;
    let mut encoder =
        base64::write::EncoderWriter::new(Vec::with_capacity(encoded_length), &STANDARD);
    let mut hash = Sha256::new();
    let mut offset = 0;
    let mut buffer = [0u8; 16 * 1024];
    while offset < expected_bytes {
        let n = (expected_bytes - offset).min(buffer.len() as u64) as usize;
        file.read_exact_at(&mut buffer[..n], offset)
            .map_err(|_| ARTIFACT_UNAVAILABLE)?;
        hash.update(&buffer[..n]);
        encoder
            .write_all(&buffer[..n])
            .map_err(|_| ARTIFACT_UNAVAILABLE)?;
        offset += n as u64;
    }
    let sha256 = format!("{:x}", hash.finalize());
    let matches = bool::from(sha256.as_bytes().ct_eq(expected_sha256.as_bytes()));
    if !ends_at(file, expected_bytes) || !observation.unchanged() {
        return Err(ARTIFACT_UNAVAILABLE);
    }
    if !matches {
        return Err(ARTIFACT_STALE);
    }
    Ok(ArtifactBlob {
        bytes: expected_bytes,
        sha256,
        base64: String::from_utf8(encoder.finish().map_err(|_| ARTIFACT_UNAVAILABLE)?)
            .map_err(|_| ARTIFACT_UNAVAILABLE)?,
    })
}

// Some virtual regular files report a nominal (often zero) stat length.
// Never issue or redeem a digest for a prefix presented as the whole file.
fn ends_at(file: &File, offset: u64) -> bool {
    let mut one = [0];
    loop {
        match file.read_at(&mut one, offset) {
            Ok(n) => return n == 0,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{Seek, SeekFrom},
    };
    const SHA: &str = "5d8d910591d272938aef5f966e0816e374beaf7b5adf02cca5f8f770596c2ce3";
    const EMPTY_SHA: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    #[test]
    fn binary_and_empty_roundtrip_preserve_shared_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sample");
        for (data, sha, encoded) in [
            (&[0u8, 255, 1, 254][..], SHA, "AP8B/g=="),
            (&[][..], EMPTY_SHA, ""),
        ] {
            fs::write(&p, data).unwrap();
            let mut file = File::open(&p).unwrap();
            assert!(ends_at(&file, data.len() as u64));
            if !data.is_empty() {
                assert!(!ends_at(&file, 0));
            }
            file.seek(SeekFrom::Start(19)).unwrap();
            let inspection = inspect_artifact_descriptor(&file, data.len() as u64).unwrap();
            assert_eq!(
                (inspection.bytes, inspection.sha256.as_str()),
                (data.len() as u64, sha)
            );
            let blob =
                read_artifact_descriptor(&file, inspection.bytes, &inspection.sha256).unwrap();
            assert_eq!(
                (blob.bytes, blob.sha256.as_str(), blob.base64.as_str()),
                (data.len() as u64, sha, encoded)
            );
            assert_eq!(file.stream_position().unwrap(), 19);
        }
    }

    #[test]
    fn equal_length_replacement_and_size_change_are_stale_but_bad_claims_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample");
        fs::write(&path, [0u8, 255, 1, 254]).unwrap();
        let f = File::open(&path).unwrap();
        let receipt = inspect_artifact_descriptor(&f, 4).unwrap();
        fs::write(&path, b"diff").unwrap();
        assert_eq!(
            read_artifact_descriptor(&f, 4, &receipt.sha256).err(),
            Some(ARTIFACT_STALE)
        );
        assert_eq!(
            read_artifact_descriptor(&f, 0, &receipt.sha256).err(),
            Some(ARTIFACT_STALE)
        );
        for bad in [SHA.to_uppercase(), String::new(), "z".repeat(64)] {
            assert_eq!(
                read_artifact_descriptor(&f, 0, &bad).err(),
                Some(ARTIFACT_UNAVAILABLE)
            );
        }
        assert_eq!(
            inspect_artifact_descriptor(&f, 0).err(),
            Some(ARTIFACT_UNAVAILABLE)
        );
    }

    #[test]
    fn physical_cap_and_unsafe_descriptors_never_expose_bytes_or_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample");
        let w = File::create(&path).unwrap();
        let f = File::open(&path).unwrap();
        let cap = MAX_ARTIFACT_DESCRIPTOR_BYTES;
        w.set_len(cap).unwrap();
        let receipt = inspect_artifact_descriptor(&f, cap).unwrap();
        assert_eq!(
            read_artifact_descriptor(&f, cap, &receipt.sha256)
                .unwrap()
                .base64
                .len(),
            (cap as usize).div_ceil(3) * 4
        );
        w.set_len(cap + 1).unwrap();
        assert_eq!(
            inspect_artifact_descriptor(&f, cap + 1).err(),
            Some(ARTIFACT_UNAVAILABLE)
        );
        assert_eq!(
            read_artifact_descriptor(&f, cap + 1, SHA).err(),
            Some(ARTIFACT_UNAVAILABLE)
        );
        assert_eq!(
            read_artifact_descriptor(&f, cap, SHA).err(),
            Some(ARTIFACT_STALE)
        );
        let directory = File::open(dir.path()).unwrap();
        let pathfd: File =
            rustix::fs::open(&path, rustix::fs::OFlags::PATH, rustix::fs::Mode::empty())
                .unwrap()
                .into();
        fs::hard_link(&path, dir.path().join("second")).unwrap();
        for invalid in [&w, &directory, &pathfd, &f] {
            assert_eq!(
                inspect_artifact_descriptor(invalid, 0).err(),
                Some(ARTIFACT_UNAVAILABLE)
            );
            assert_eq!(
                read_artifact_descriptor(invalid, 0, SHA).err(),
                Some(ARTIFACT_UNAVAILABLE)
            );
        }
    }
    #[test]
    fn observation_rejects_a_change_during_a_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample");
        fs::write(&path, b"x").unwrap();
        let file = File::open(&path).unwrap();
        let observation = Observation::begin(&file).unwrap();
        fs::write(&path, b"xx").unwrap();
        assert!(!observation.unchanged());
    }
}
