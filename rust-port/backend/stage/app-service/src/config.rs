//! Compatibility surface for the canonical normalizer and a staged fixture adapter.
pub use relai_config_domain::config::normalize;
pub(crate) use relai_config_domain::config::{string, trim, truthy};

#[cfg(unix)]
mod persisted {
    use super::*;
    use relai_config_domain::config::number;
    use serde_json::{Value, json};
    use crate::onboarding::{Slot, Store, bounded_json, epoch_millis};
    use std::{
        fs::File,
        io::{self, Write},
    };

    const MAIN: &str = "config.json";
    const BACKUP: &str = "config.json.bak";

    fn needs_upgrade(input: &Value) -> bool {
        match input.get("version") {
            None => true,
            Some(v) if !truthy(v) => true,
            Some(v) => number(Some(v)).is_some_and(|n| n < 7.) || trim(&string(v)) == "-Infinity",
        }
    }

    impl Store {
        /// Inspect/upgrade only the two known config slots in the explicitly
        /// supplied private fixture. Never follow stateDir, auditLogPath or workspace
        /// paths. Use the fixture itself for the virtual home and cwd.
        pub fn fixture_config(&self, ensure: bool) -> io::Result<Value> {
            let _lock = self.lock()?;
            self.load_config_locked(ensure)?
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Config not found."))
        }

        fn quarantine_config(&self, bytes: &[u8]) -> io::Result<()> {
            // Never overwrite an earlier archive, including on a timestamp collision.
            let mut archive = tempfile::NamedTempFile::new_in(&self.root)?;
            archive.write_all(bytes)?;
            archive.as_file().sync_all()?;
            archive
                .persist_noclobber(
                    self.root
                        .join(format!("{MAIN}.invalid-{}", epoch_millis()?)),
                )
                .map_err(|e| e.error)?;
            File::open(&self.root)?.sync_all()
        }

        pub(crate) fn load_config_locked(&self, ensure: bool) -> io::Result<Option<Value>> {
            let defaults =
                || normalize(&json!({}), &self.root, &self.root).map_err(io::Error::other);
            match self.read_slot(MAIN)? {
                Slot::Missing if !ensure => Ok(None),
                Slot::Missing => {
                    let config = defaults()?;
                    self.publish(MAIN, &bounded_json(&config)?)?;
                    Ok(Some(config))
                }
                Slot::Valid(parsed, previous) => {
                    let config =
                        normalize(&parsed, &self.root, &self.root).map_err(io::Error::other)?;
                    if needs_upgrade(&parsed) {
                        let normalized = bounded_json(&config)?;
                        // A linked, public or oversized backup must not be replaced.
                        self.read_slot(BACKUP)?;
                        self.publish(BACKUP, &previous)?;
                        self.publish(MAIN, &normalized)?;
                    }
                    Ok(Some(config))
                }
                Slot::Invalid(original) => {
                    let config = match self.read_slot(BACKUP)? {
                        Slot::Valid(parsed, _) => {
                            normalize(&parsed, &self.root, &self.root).map_err(io::Error::other)?
                        }
                        _ if ensure => defaults()?,
                        _ => {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Config file is corrupted or empty.",
                            ));
                        }
                    };
                    let normalized = bounded_json(&config)?;
                    self.quarantine_config(&original)?;
                    // Never rotate corrupt primary bytes into the only viable backup.
                    self.publish(MAIN, &normalized)?;
                    Ok(Some(config))
                }
            }
        }
    }
}
