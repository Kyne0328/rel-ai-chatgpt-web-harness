//! A fixed document in a shell-selected profile. No renderer/connector path,
//! arbitrary filename, remote operation, geometry policy or window handles.
use serde::{Deserialize, Serialize};
#[cfg(feature = "desktop-window-session")]
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

mod native_profile;
pub use native_profile::restore_native;
#[cfg(windows)]
mod windows_links;

const FILE: &str = "dashboard-window-state.json";
const MAX: u64 = 4096;

#[derive(Debug, Copy, Clone, PartialEq, Deserialize, Serialize)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Bounds {
    fn valid(self) -> bool {
        [self.x, self.y, self.width, self.height]
            .into_iter()
            .all(f64::is_finite)
            && self.width > 0.
            && self.height > 0.
    }
}

#[derive(Deserialize, Serialize)]
struct Document {
    version: u8,
    #[serde(flatten)]
    bounds: Bounds,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid dashboard session")
}

#[cfg(feature = "desktop-window-session")]
fn number(value: &OsString) -> io::Result<f64> {
    value
        .to_str()
        .filter(|value| value.len() <= 32)
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .ok_or_else(invalid)
}

fn regular(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        } // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return false;
        }
    }
    meta.is_file()
}

/// The host supplies its own profile directory, not a path from the dashboard.
pub fn restore(profile: &Path) -> io::Result<Option<Bounds>> {
    let path = profile.join(FILE);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !regular(&meta) || meta.len() > MAX {
        return Err(invalid());
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let f = opts.open(path)?;
    #[cfg(windows)]
    if !windows_links::single_file(&f)? {
        return Err(invalid());
    }
    if !regular(&f.metadata()?) {
        return Err(invalid());
    }
    let mut buf = Vec::new();
    f.take(MAX + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX {
        return Err(invalid());
    }
    let Ok(doc) = serde_json::from_slice::<Document>(&buf) else {
        return Ok(None);
    };
    Ok((doc.version == 2 && doc.bounds.valid()).then_some(doc.bounds))
}

/// Secure the new file before publication. A failure must never truncate or
/// unlink the existing document; a symlink/device is not a preference file.
pub fn save(profile: &Path, bounds: Bounds) -> io::Result<()> {
    if !bounds.valid() {
        return Err(invalid());
    }
    let path = profile.join(FILE);
    fs::create_dir_all(profile)?;
    native_profile::real_dir(profile)?;
    match fs::symlink_metadata(&path) {
        Ok(m) if !regular(&m) => return Err(invalid()),
        Ok(_) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    prepared(profile, bounds)?.persist(path)?;
    Ok(())
}

fn prepared(profile: &Path, bounds: Bounds) -> io::Result<tempfile::NamedTempFile> {
    let mut temp = tempfile::NamedTempFile::new_in(profile)?;
    let text = serde_json::to_vec_pretty(&Document { version: 2, bounds })?;
    temp.write_all(&text)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

/// Native window event adapter: coalesce consecutive moves into one replacement.
/// The sole writer joins at final exit, so an earlier write cannot win a race.
pub struct SessionWriter {
    shared: std::sync::Arc<(std::sync::Mutex<Pending>, std::sync::Condvar)>,
    thread: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
}

#[derive(Default)]
struct Pending {
    value: Option<Bounds>,
    revision: u64,
    closing: bool,
}

impl SessionWriter {
    pub fn start(profile: std::path::PathBuf, restored: Option<Bounds>) -> io::Result<Self> {
        use std::{
            sync::{Arc, Condvar, Mutex},
            time::Duration,
        };
        let shared = Arc::new((
            Mutex::new(Pending {
                value: restored,
                ..Default::default()
            }),
            Condvar::new(),
        ));
        let task = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("dashboard-window-state".into())
            .spawn(move || {
                let (state, signal) = &*task;
                let mut completed = 0;
                let mut retry_at_close = false;
                loop {
                    let Ok(s) = state.lock() else { return };
                    let Ok(mut s) = signal.wait_while(s, |s| !s.closing && s.revision == completed)
                    else {
                        return;
                    };
                    if !s.closing {
                        let seen = s.revision;
                        let Ok((new, timeout)) =
                            signal.wait_timeout_while(s, Duration::from_millis(250), |s| {
                                !s.closing && s.revision == seen
                            })
                        else {
                            return;
                        };
                        s = new;
                        if !s.closing && !timeout.timed_out() {
                            continue;
                        }
                    }
                    let (revision, value, closing) = (s.revision, s.value, s.closing);
                    drop(s);
                    if (revision != completed || (closing && retry_at_close))
                        && let Some(bounds) = value
                    {
                        retry_at_close = save(&profile, bounds).is_err();
                    }
                    completed = revision;
                    if closing {
                        return;
                    }
                }
            })?;
        Ok(Self {
            shared,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub fn observe(&self, bounds: Bounds) {
        if !bounds.valid() {
            return;
        }
        let (state, signal) = &*self.shared;
        if let Ok(mut s) = state.lock()
            && !s.closing
            && s.value != Some(bounds)
        {
            s.value = Some(bounds);
            s.revision = s.revision.wrapping_add(1);
            signal.notify_one();
        }
    }

    pub fn finish(&self) {
        if let Ok(mut thread) = self.thread.lock()
            && let Some(thread) = thread.take()
        {
            let (state, signal) = &*self.shared;
            if let Ok(mut s) = state.lock() {
                s.closing = true;
                signal.notify_one();
            }
            let _ = thread.join();
        }
    }
}

impl Drop for SessionWriter {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Only the installed Electron main process uses this fixed local interface.
#[cfg(feature = "desktop-window-session")]
pub fn shell_command(profile: &Path, words: &[OsString]) -> Result<(), Box<dyn std::error::Error>> {
    match words {
        [verb] if verb == "read" => {
            let doc = restore(profile)?.map(|bounds| Document { version: 2, bounds });
            println!("{}", serde_json::to_string(&doc)?);
        }
        [verb, restore, ax, ay, aw, ah, x, y, width, height] if verb == "place" => {
            let area = relai_window_placement::Rect {
                x: number(ax)?,
                y: number(ay)?,
                width: number(aw)?,
                height: number(ah)?,
            };
            if area.width <= 0. || area.height <= 0. {
                return Err(invalid().into());
            }
            let saved = match restore.to_str() {
                Some("0") => None,
                Some("1") => {
                    let saved = relai_window_placement::Rect {
                        x: number(x)?,
                        y: number(y)?,
                        width: number(width)?,
                        height: number(height)?,
                    };
                    if saved.width <= 0. || saved.height <= 0. {
                        return Err(invalid().into());
                    }
                    Some(saved)
                }
                _ => return Err(invalid().into()),
            };
            let placed = relai_window_placement::place(Some(area), saved);
            println!(
                "{}",
                serde_json::json!({
                    "x": placed.x,
                    "y": placed.y,
                    "width": placed.width,
                    "height": placed.height
                })
            );
        }
        [verb, ax, ay, aw, ah, x, y, width, height] if verb == "save" => {
            let area = relai_window_placement::Rect {
                x: number(ax)?,
                y: number(ay)?,
                width: number(aw)?,
                height: number(ah)?,
            };
            let raw = relai_window_placement::Rect {
                x: number(x)?,
                y: number(y)?,
                width: number(width)?,
                height: number(height)?,
            };
            if area.width <= 0. || area.height <= 0. || raw.width <= 0. || raw.height <= 0. {
                return Err(invalid().into());
            }
            let placed = relai_window_placement::place(Some(area), Some(raw));
            let bounds = Bounds {
                x: placed.x,
                y: placed.y,
                width: placed.width,
                height: placed.height,
            };
            save(profile, bounds)?;
            println!("{}", serde_json::to_string(&bounds)?);
        }
        _ => return Err(invalid().into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restores_existing_v2_file_and_commits_last_complete_value() {
        let p = tempfile::tempdir().unwrap();
        let file = p.path().join(FILE);
        assert_eq!(restore(p.path()).unwrap(), None);
        fs::write(
            &file,
            br#"{"version":2,"x":-1002,"y":30,"width":945,"height":600}"#,
        )
        .unwrap();
        let mut b = restore(p.path()).unwrap().unwrap();
        assert_eq!(b.x, -1002.);
        b.width = 1130.;
        save(p.path(), b).unwrap();
        assert_eq!(restore(p.path()).unwrap(), Some(b));
        let bytes = fs::read(&file).unwrap();
        assert!(
            save(
                p.path(),
                Bounds {
                    width: f64::NAN,
                    ..b
                }
            )
            .is_err()
        );
        assert_eq!(fs::read(file).unwrap(), bytes);
    }
    #[test]
    fn final_exit_flushes_most_recent_geometry_synchronously() {
        let root = tempfile::tempdir().unwrap();
        let writer = SessionWriter::start(root.path().to_owned(), None).unwrap();
        let sample = |x| Bounds {
            x,
            y: 0.,
            width: 950.,
            height: 650.,
        };
        for i in 0..50 {
            writer.observe(sample(i as f64));
        }
        writer.finish();
        assert_eq!(restore(root.path()).unwrap(), Some(sample(49.)));
        writer.observe(sample(200.));
        writer.finish();
        assert_eq!(restore(root.path()).unwrap(), Some(sample(49.)));
    }
    #[test]
    fn fixed_name_no_bad_version_or_unbounded_input() {
        let p = tempfile::tempdir().unwrap();
        let file = p.path().join(FILE);
        for data in [
            "{}",
            "broken json",
            r#"{"version":1,"x":0,"y":0,"width":900,"height":650}"#,
        ] {
            fs::write(&file, data).unwrap();
            assert_eq!(restore(p.path()).unwrap(), None);
        }
        fs::write(file, vec![b' '; MAX as usize + 1]).unwrap();
        assert!(restore(p.path()).is_err());
        #[cfg(feature = "desktop-window-session")]
        assert!(shell_command(p.path(), &["read".into(), "another.json".into()]).is_err());
    }
    #[test]
    #[cfg(unix)]
    fn refuses_linked_document_without_touching_target() {
        let p = tempfile::tempdir().unwrap();
        let target = p.path().join("other");
        fs::write(&target, b"unchanged").unwrap();
        std::os::unix::fs::symlink(&target, p.path().join(FILE)).unwrap();
        assert!(restore(p.path()).is_err());
        assert!(
            save(
                p.path(),
                Bounds {
                    x: 0.,
                    y: 0.,
                    width: 900.,
                    height: 600.
                }
            )
            .is_err()
        );
        assert_eq!(fs::read(target).unwrap(), b"unchanged");
    }
}
