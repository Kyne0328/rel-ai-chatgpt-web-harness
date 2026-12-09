//! Native first-launch handoff; no renderer, MCP call, CLI option or user-selected path.
use super::{Bounds, FILE, invalid, prepared, restore};
use std::{fs, io, path::Path};
const STOCK: &str = "Rel.AI MCP";

pub(super) fn real_dir(path: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(invalid());
        }
    }
    if m.is_dir() { Ok(()) } else { Err(invalid()) }
}

/// Tauri selects the OS config root / bundle identifier. Electron stock userData
/// is the same OS config root / app name; never consult a development profile hint.
pub fn restore_native(native: &Path) -> io::Result<Option<Bounds>> {
    if !native.is_absolute() || native.file_name().is_none() {
        return Err(invalid());
    }
    let stock = native.parent().ok_or_else(invalid)?.join(STOCK);
    if native == stock {
        return Err(invalid());
    }
    match real_dir(native) {
        Ok(()) => match fs::symlink_metadata(native.join(FILE)) {
            // Invalid native state is not missing: do not import over it.
            Ok(_) => return restore(native),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    if real_dir(&stock).is_err() {
        return Ok(None);
    }
    let Some(bounds) = restore(&stock).ok().flatten() else {
        return Ok(None);
    };
    fs::create_dir_all(native)?;
    real_dir(native)?;
    match prepared(native, bounds)?.persist_noclobber(native.join(FILE)) {
        Ok(_) => Ok(Some(bounds)),
        // Never replace another native owner's newly committed record.
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => restore(native),
        Err(e) => Err(e.error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_window_session::{SessionWriter, save};
    const V2: &[u8] = br#"{ "version": 2, "x": -1440, "y": 43, "width": 934, "height": 623 }"#;
    fn bounds(x: f64) -> Bounds {
        Bounds {
            x,
            y: 43.,
            width: 934.,
            height: 623.,
        }
    }

    #[test]
    fn import_then_native_shutdown_and_reopen_preserve_stock_bytes() {
        let t = tempfile::tempdir().unwrap();
        let native = t.path().join("com.relai.mcp");
        let stock = t.path().join(STOCK);
        fs::create_dir(&stock).unwrap();
        fs::write(stock.join(FILE), V2).unwrap();
        assert_eq!(restore_native(&native).unwrap(), Some(bounds(-1440.)));
        assert_eq!(restore(&native).unwrap(), Some(bounds(-1440.)));
        let writer = SessionWriter::start(native.clone(), Some(bounds(-1440.))).unwrap();
        for x in [-1000., 20., 333.] {
            writer.observe(bounds(x));
        }
        writer.finish();
        assert_eq!(restore_native(&native).unwrap(), Some(bounds(333.)));
        assert_eq!(fs::read(stock.join(FILE)).unwrap(), V2);
    }
    #[test]
    fn corrupt_or_unversioned_native_is_not_an_import_trigger() {
        let t = tempfile::tempdir().unwrap();
        let native = t.path().join("com.relai.mcp");
        let stock = t.path().join(STOCK);
        fs::create_dir(&stock).unwrap();
        fs::write(stock.join(FILE), b"broken").unwrap();
        assert_eq!(restore_native(&native).unwrap(), None);
        assert!(!native.exists());
        save(&stock, bounds(10.)).unwrap();
        fs::create_dir(&native).unwrap();
        for bytes in [b"truncated".as_slice(), br#"{"version":1}"#] {
            fs::write(native.join(FILE), bytes).unwrap();
            assert_eq!(restore_native(&native).unwrap(), None);
            assert_eq!(fs::read(native.join(FILE)).unwrap(), bytes);
        }
    }
    #[test]
    fn hard_linked_source_does_not_initialize_the_native_profile() {
        let t = tempfile::tempdir().unwrap();
        let native = t.path().join("com.relai.mcp");
        let stock = t.path().join(STOCK);
        let other = t.path().join("unrelated");
        fs::create_dir(&stock).unwrap();
        fs::write(&other, V2).unwrap();
        fs::hard_link(&other, stock.join(FILE)).unwrap();
        assert_eq!(restore_native(&native).unwrap(), None);
        assert!(!native.exists());
        assert_eq!(fs::read(other).unwrap(), V2);
    }
    #[cfg(unix)]
    #[test]
    fn links_at_source_or_destination_are_not_imported() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().unwrap();
        let native = t.path().join("com.relai.mcp");
        let stock = t.path().join(STOCK);
        let other = t.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join(FILE), V2).unwrap();
        symlink(&other, &stock).unwrap();
        assert_eq!(restore_native(&native).unwrap(), None);
        fs::remove_file(&stock).unwrap();
        fs::create_dir(&stock).unwrap();
        symlink(other.join(FILE), stock.join(FILE)).unwrap();
        assert_eq!(restore_native(&native).unwrap(), None);
        fs::remove_file(stock.join(FILE)).unwrap();
        fs::write(stock.join(FILE), V2).unwrap();
        symlink(&other, &native).unwrap();
        assert!(restore_native(&native).is_err());
        fs::remove_file(&native).unwrap();
        fs::create_dir(&native).unwrap();
        symlink(other.join(FILE), native.join(FILE)).unwrap();
        assert!(restore_native(&native).is_err());
        assert_eq!(fs::read(other.join(FILE)).unwrap(), V2);
    }
}
