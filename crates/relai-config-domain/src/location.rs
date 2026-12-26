//! Configuration selection and primary-only read observation.
#[cfg(unix)]
use crate::storage::*;
use crate::{config, lexical_absolute};
use serde_json::Value;
use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::{
    ffi::{CStr, CString},
    fs::{self, File},
};

mod doctor;
pub use doctor::{ConfiguredProjectNames, ConfiguredProjectSummary, PrivacyPreferences};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{PinnedWindowsDirectory, WindowsPortableRestartHold};

#[derive(Clone)]
pub struct ConfigLocation {
    selected: PathBuf,
    absolute: PathBuf,
    home: PathBuf,
    cwd: PathBuf,
    state_override: Option<PathBuf>,
}

impl ConfigLocation {
    pub fn from_process() -> io::Result<Self> {
        let home =
            env::home_dir().ok_or_else(|| io::Error::other("Cannot determine home directory."))?;
        let cwd = env::current_dir()?;
        let config = env::var_os("REL_AI_MCP_CONFIG");
        let state = env::var_os("REL_AI_MCP_STATE_DIR");
        Self::from_parts(home, cwd, config, state)
    }

    pub fn from_parts(
        home: PathBuf,
        cwd: PathBuf,
        config: Option<OsString>,
        state: Option<OsString>,
    ) -> io::Result<Self> {
        let home = if home.is_absolute() {
            home
        } else {
            cwd.join(home)
        };
        let home = lexical_absolute(&home);
        let selected = config
            .filter(|raw| !raw.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".rel-ai-mcp/config.json"));
        // Override paths are literal, including a leading tilde. Relative
        // overrides are relative to the real current directory, not home.
        #[cfg(windows)]
        windows::validate_selection(&selected)?;
        let absolute = if selected.is_absolute() {
            lexical_absolute(&selected)
        } else {
            lexical_absolute(&cwd.join(&selected))
        };
        if absolute.file_name().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid config path.",
            ));
        }
        Ok(Self {
            selected,
            absolute,
            home,
            cwd,
            state_override: state.filter(|raw| !raw.is_empty()).map(PathBuf::from),
        })
    }

    pub fn config_path(&self) -> &Path {
        &self.selected
    }

    /// Mirrors stateLayout's separate state selection; this function does not
    /// open or create it. REL_AI_MCP_STATE_DIR never selects config.json.
    pub fn state_dir(&self, config: &Value) -> PathBuf {
        self.state_override.clone().unwrap_or_else(|| {
            config["stateDir"]
                .as_str()
                .filter(|raw| !raw.is_empty())
                .map_or_else(|| self.home.join(".rel-ai-mcp"), PathBuf::from)
        })
    }

    pub fn absolute_path(&self) -> &Path {
        &self.absolute
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn state_override(&self) -> Option<&Path> {
        self.state_override.as_deref()
    }

    #[cfg(unix)]
    fn name(&self) -> io::Result<CString> {
        c_name(self.absolute.file_name().expect("checked config leaf"))
    }

    #[cfg(unix)]
    fn directory(&self) -> io::Result<Directory> {
        open_directory(self.absolute.parent().expect("checked config parent")).map(Directory)
    }

    pub fn normalize(&self, input: &Value) -> io::Result<Value> {
        config::normalize(input, &self.home, &self.cwd)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }
}

#[cfg(unix)]
struct Directory(File);

#[cfg(unix)]
impl Directory {
    fn existing(&self, name: &CStr) -> io::Result<Option<(File, fs::Metadata)>> {
        existing(&self.0, name)
    }

    fn read(&self, name: &CStr) -> io::Result<Slot> {
        read_slot(&self.0, name)
    }

    fn check(&self, name: &CStr, expected: &Snapshot) -> io::Result<()> {
        verify_snapshot(&self.0, name, expected)
    }
}

pub fn legacy_version(value: &Value) -> bool {
    let Some(version) = value.get("version").filter(|v| config::truthy(v)) else {
        return true;
    };
    match version {
        Value::Number(n) => n.as_f64().is_some_and(|v| v < 7.),
        Value::Bool(true) => true,
        Value::String(_) | Value::Array(_) => {
            let text = config::string(version);
            let text = config::trim(&text);
            if text.is_empty() || text == "-Infinity" {
                return true;
            }
            let radix = match text.get(..2) {
                Some("0x" | "0X") => 16,
                Some("0o" | "0O") => 8,
                Some("0b" | "0B") => 2,
                _ => 0,
            };
            if radix != 0 {
                let digits = &text[2..];
                return !digits.is_empty()
                    && digits
                        .chars()
                        .try_fold(0., |n, v| {
                            v.to_digit(radix)
                                .map(|part| n * f64::from(radix) + f64::from(part))
                        })
                        .is_some_and(|n| n < 7.);
            }
            text.parse::<f64>().is_ok_and(|v| v.is_finite() && v < 7.)
        }
        _ => false,
    }
}
