//! Windows desktop diagnostic export. The dashboard IPC owner has already
//! authorized the sender, added metadata-only crash entries and sanitized
//! the report. No caller path, filename, timestamp or command is accepted.
use serde::Deserialize;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const LIMIT: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
struct Report {
    #[serde(rename = "desktopCrashDumps")]
    dumps: Vec<serde::de::IgnoredAny>,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn render(report: &str, stamp: &str) -> io::Result<Option<(String, String)>> {
    if report.len() > LIMIT {
        return Ok(None);
    }
    if super::millis(stamp).is_none()
        || !report.starts_with('{')
        || serde_json::from_str::<Report>(report)?.dumps.len() > 20
    {
        return Err(invalid());
    }
    // Preserve JSON.stringify's member order, number formatting and escaped
    // UTF-16. Only add the exact two-space envelope indent to the validated
    // pretty-printed object; the byte limit includes the entire final file.
    let prefix =
        format!("{{\n  \"schemaVersion\": 1,\n  \"exportedAt\": \"{stamp}\",\n  \"report\": ");
    let size = prefix.len() + report.len() + report.matches('\n').count() * 2 + 2;
    if size > LIMIT {
        return Ok(None);
    }
    let payload = format!("{prefix}{}\n}}", report.replace('\n', "\n  "));
    let day = stamp[..10].replace('-', "");
    let time = stamp[11..19].replace(':', "");
    Ok(Some((
        format!("relai-diagnostic-state-{day}-{time}Z.json"),
        payload,
    )))
}

#[cfg(windows)]
fn directory_handle(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let dir = fs::OpenOptions::new()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(invalid());
    }
    Ok(dir)
}

fn export(profile: &Path, report: &str, stamp: &str) -> io::Result<Option<String>> {
    let Some((name, text)) = render(report, stamp)? else {
        return Ok(None);
    };
    if !profile.is_absolute() || profile.parent().is_none() {
        return Err(invalid());
    }
    // The Electron session's userData directory is the child cwd. Keep the
    // profile and every parent held against reparse/rename until publication.
    #[cfg(windows)]
    let _profile = {
        use std::path::{Component, Prefix};
        if !matches!(profile.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err(invalid());
        }
        let parents = profile.ancestors().collect::<Vec<_>>();
        parents
            .into_iter()
            .rev()
            .skip(1)
            .map(directory_handle)
            .collect::<io::Result<Vec<_>>>()?
    };
    let dir = profile.join("diagnostics");
    match fs::create_dir(&dir) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    #[cfg(windows)]
    let _directory = directory_handle(&dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(invalid());
    }
    let path = dir.join(&name);
    drop(super::existing(&path)?);
    let mut staged = tempfile::NamedTempFile::new_in(&dir)?;
    staged.write_all(text.as_bytes())?;
    staged.as_file().sync_all()?;
    // Two exports in one UTC second retain the original replace semantics,
    // but never truncate a live file or follow a linked destination.
    drop(super::existing(&path)?);
    staged.persist(&path)?;
    Ok(Some(name))
}

#[cfg(windows)]
pub(crate) fn serve() -> io::Result<()> {
    use std::io::Read;
    let mut report = String::new();
    io::stdin()
        .lock()
        .take(LIMIT as u64 + 1)
        .read_to_string(&mut report)?;
    let receipt = match export(
        &std::env::current_dir()?,
        &report,
        &relai_config_domain::iso_now()?,
    )? {
        Some(filename) => serde_json::json!({"filename": filename}),
        None => serde_json::json!({"tooLarge": true}),
    };
    writeln!(io::stdout().lock(), "{receipt}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAMP: &str = "2026-07-25T07:30:45.123Z";
    const REPORT: &str = "{\n  \"visible\": \"Ω\",\n  \"desktopCrashDumps\": []\n}";

    #[test]
    fn exact_legacy_bytes_and_utf8_cap_include_the_envelope() {
        let (name, text) = render(REPORT, STAMP).unwrap().unwrap();
        assert_eq!(name, "relai-diagnostic-state-20260725-073045Z.json");
        assert_eq!(
            text,
            "{\n  \"schemaVersion\": 1,\n  \"exportedAt\": \"2026-07-25T07:30:45.123Z\",\n  \"report\": {\n    \"visible\": \"Ω\",\n    \"desktopCrashDumps\": []\n  }\n}"
        );
        let exact = REPORT.replace('Ω', &format!("Ω{}", "x".repeat(LIMIT - text.len())));
        assert_eq!(render(&exact, STAMP).unwrap().unwrap().1.len(), LIMIT);
        assert!(render(&exact.replace('Ω', "Ωx"), STAMP).unwrap().is_none());
        assert!(render("{}", STAMP).is_err());
        assert!(render(REPORT, "../file").is_err());
    }

    #[test]
    fn same_second_replaces_regular_file_but_never_a_link_or_partial_document() {
        let tmp = tempfile::tempdir().unwrap();
        let name = export(tmp.path(), REPORT, STAMP).unwrap().unwrap();
        let file = tmp.path().join("diagnostics").join(&name);
        let replacement = REPORT.replace('Ω', "next");
        assert_eq!(export(tmp.path(), &replacement, STAMP).unwrap(), Some(name));
        let saved = fs::read(&file).unwrap();
        assert_eq!(
            saved,
            render(&replacement, STAMP).unwrap().unwrap().1.as_bytes()
        );
        assert!(export(tmp.path(), "{", STAMP).is_err());
        fs::hard_link(&file, tmp.path().join("owned-copy")).unwrap();
        assert!(export(tmp.path(), REPORT, STAMP).is_err());
        assert_eq!(fs::read(file).unwrap(), saved);
        assert_eq!(
            fs::read_dir(tmp.path().join("diagnostics"))
                .unwrap()
                .count(),
            1
        );
    }
}
