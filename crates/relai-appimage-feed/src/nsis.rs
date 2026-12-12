//! electron-updater resolves an NSIS sidecar by appending .blockmap to
//! the final installer URL. It is a gzip member, not an AppImage trailer.
use super::{
    File, MAX_JSON, MAX_MAP, Path, Read, Result, Seek, SeekFrom, identity, open_input, verify_map,
};
use flate2::bufread::GzDecoder;

pub(super) fn check(dir: &Path, name: &str, file: &mut File, size: u64) -> Result<()> {
    // The NSIS bootstrapper can itself be a 32-bit PE with an x64 payload.
    let mut dos = [0_u8; 64];
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..].try_into()?);
    if &dos[..2] != b"MZ" || offset < 64 {
        return Err("expected a Windows setup executable".into());
    }
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut pe = [0; 6];
    file.read_exact(&mut pe)?;
    if &pe[..4] != b"PE\0\0" || !matches!(&pe[4..], [0x4c, 0x01] | [0x64, 0x86]) {
        return Err("unexpected Windows installer PE header".into());
    }

    let path = dir.join(format!("{name}.blockmap"));
    let map = open_input(&path)?;
    let before = identity(&map)?;
    let length = map.metadata()?.len();
    if !(1..=u64::from(MAX_MAP)).contains(&length) {
        return Err("invalid Windows installer block map length".into());
    }
    let mut compressed = Vec::with_capacity(length as usize);
    (&map).take(length + 1).read_to_end(&mut compressed)?;
    if compressed.len() as u64 != length
        || before != identity(&map)?
        || before != identity(&open_input(&path)?)?
    {
        return Err("Windows installer block map changed while reading".into());
    }
    let mut decoder = GzDecoder::new(compressed.as_slice());
    let mut json = Vec::new();
    decoder.by_ref().take(MAX_JSON + 1).read_to_end(&mut json)?;
    if json.len() as u64 > MAX_JSON || !decoder.into_inner().is_empty() {
        return Err("invalid Windows installer gzip block map".into());
    }
    verify_map(&json, size)
}
