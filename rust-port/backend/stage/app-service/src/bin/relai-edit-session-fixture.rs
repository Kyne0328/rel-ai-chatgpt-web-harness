//! Deliberately opt-in atomic editor: every session owns a brand-new disposable
//! private directory. No caller path, existing workspace, network, or execution.
#[cfg(unix)]
mod unix {
    use relai_rust::edit_plan;
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        fs::{self, OpenOptions},
        io::{self, BufRead, Read, Write},
        os::unix::fs::OpenOptionsExt,
        path::{Path, PathBuf},
    };

    fn digest(text: &[u8]) -> String {
        format!("{:x}", Sha256::digest(text))
    }

    struct Plan {
        id: String,
        before: String,
        after: String,
    }

    enum Phase {
        Reset,
        Open,
        Pending(Plan),
        Applied(Plan),
    }

    struct Session {
        directory: tempfile::TempDir,
        original: String,
        phase: Phase,
        revision: u64,
        nonce: [u8; 32],
    }

    fn expected_fields(input: &Value, fields: &[&str]) -> bool {
        input.as_object().is_some_and(|map| {
            map.len() == fields.len() && fields.iter().all(|name| map.contains_key(*name))
        })
    }

    fn create_new(path: &Path, data: &str) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(data.as_bytes())?;
        file.sync_all()
    }

    impl Session {
        fn target(&self) -> PathBuf {
            self.directory.path().join("fixture.txt")
        }
        fn current(&self) -> Result<(String, String), &'static str> {
            let text =
                fs::read_to_string(self.target()).map_err(|_| "Fixture file unavailable.")?;
            if text.len() > 512 * 1024 {
                return Err("Fixture file exceeds limit.");
            }
            Ok((digest(text.as_bytes()), text))
        }
        fn replace(&self, before: &str, after: &str) -> Result<(), &'static str> {
            if self.current()?.0 != before {
                return Err("Fixture changed before commit.");
            }
            let staged = self.directory.path().join(".stage");
            create_new(&staged, after).map_err(|_| "Fixture staging failed.")?;
            fs::rename(&staged, self.target()).map_err(|_| "Fixture publication failed.")?;
            fs::File::open(self.directory.path())
                .and_then(|f| f.sync_all())
                .map_err(|_| "Fixture sync failed.")?;
            if self.current()?.0 != digest(after.as_bytes()) {
                return Err("Fixture verification failed.");
            }
            Ok(())
        }

        fn call(&mut self, input: &Value) -> Result<Value, &'static str> {
            let action = input["action"].as_str().ok_or("Invalid fixture action.")?;
            match action {
                "init"
                    if expected_fields(input, &["action", "content"])
                        && matches!(self.phase, Phase::Reset) =>
                {
                    let text = input["content"]
                        .as_str()
                        .filter(|t| t.len() <= 512 * 1024 && !t.contains('\0'))
                        .ok_or("Invalid fixture content.")?;
                    create_new(&self.target(), text).map_err(|_| "Cannot initialize fixture.")?;
                    self.original = text.to_owned();
                    self.phase = Phase::Open;
                    Ok(json!({"ok":true,"state":"ready","sha256":digest(text.as_bytes())}))
                }
                "status"
                    if expected_fields(input, &["action"])
                        && !matches!(self.phase, Phase::Reset) =>
                {
                    let state = match self.phase {
                        Phase::Pending(_) => "planned",
                        Phase::Applied(_) => "applied",
                        _ => "ready",
                    };
                    Ok(json!({"ok":true,"state":state,"sha256":self.current()?.0}))
                }
                "plan"
                    if expected_fields(input, &["action", "expectedSha256", "replacements"])
                        && matches!(self.phase, Phase::Open | Phase::Pending(_)) =>
                {
                    let (_, current) = self.current()?;
                    let (receipt, after) = edit_plan::plan(&json!({
                        "content":current,"expectedSha256":input["expectedSha256"],"replacements":input["replacements"]
                    }))?;
                    self.revision = self.revision.checked_add(1).ok_or("Plan revision limit.")?;
                    let id = digest(
                        format!(
                            "{}:{}:{}:{}",
                            digest(&self.nonce),
                            self.revision,
                            receipt["oldSha256"],
                            receipt["newSha256"]
                        )
                        .as_bytes(),
                    );
                    let before = receipt["oldSha256"]
                        .as_str()
                        .ok_or("Invalid planned digest.")?
                        .to_owned();
                    self.phase = Phase::Pending(Plan {
                        id: id.clone(),
                        before,
                        after,
                    });
                    Ok(json!({"ok":true,"state":"planned","planId":id,"receipt":receipt}))
                }
                "apply" if expected_fields(input, &["action", "planId", "approved"]) => {
                    let Phase::Pending(plan) = &self.phase else {
                        return Err("No pending edit.");
                    };
                    if input["approved"] != true
                        || input["planId"].as_str() != Some(plan.id.as_str())
                    {
                        return Err("Exact current plan and explicit approval required.");
                    }
                    let after = digest(plan.after.as_bytes());
                    self.replace(&plan.before, &plan.after)?;
                    let previous = std::mem::replace(&mut self.phase, Phase::Open);
                    let Phase::Pending(plan) = previous else {
                        unreachable!()
                    };
                    self.phase = Phase::Applied(plan);
                    Ok(json!({"ok":true,"state":"applied","sha256":after}))
                }
                "rollback" if expected_fields(input, &["action", "expectedSha256", "approved"]) => {
                    let Phase::Applied(plan) = &self.phase else {
                        return Err("No applied edit.");
                    };
                    let after = digest(plan.after.as_bytes());
                    if input["approved"] != true
                        || input["expectedSha256"].as_str() != Some(after.as_str())
                    {
                        return Err(
                            "Exact applied digest and explicit rollback approval required.",
                        );
                    }
                    self.replace(&after, &self.original)?;
                    self.phase = Phase::Open;
                    Ok(json!({"ok":true,"state":"ready","sha256":digest(self.original.as_bytes())}))
                }
                _ => Err("Invalid or unavailable fixture action."),
            }
        }
    }

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        if std::env::args_os().nth(1).as_deref()
            != Some(std::ffi::OsStr::new("--owned-edit-fixture"))
            || std::env::args_os().nth(2).is_some()
        {
            return Err("Explicit --owned-edit-fixture required.".into());
        }
        let directory = tempfile::Builder::new()
            .prefix("relai-owned-edit-session-")
            .tempdir_in("/tmp")?;
        let mut nonce = [0_u8; 32];
        fs::File::open("/dev/urandom")?.read_exact(&mut nonce)?;
        let mut session = Session {
            directory,
            original: String::new(),
            phase: Phase::Reset,
            revision: 0,
            nonce,
        };
        let mut input = io::stdin().lock();
        let mut output = io::stdout().lock();
        let mut frame = Vec::new();
        for _ in 0..64 {
            frame.clear();
            if (&mut input)
                .take(2 * 1024 * 1024 + 1)
                .read_until(b'\n', &mut frame)?
                == 0
            {
                break;
            }
            if frame.len() > 2 * 1024 * 1024 {
                break;
            }
            let result = serde_json::from_slice(&frame)
                .map_err(|_| "Invalid JSON fixture request.")
                .and_then(|v| session.call(&v));
            writeln!(
                output,
                "{}",
                result.unwrap_or_else(|e| json!({"ok":false,"error":e}))
            )?;
            output.flush()?;
        }
        session.directory.close()?;
        Ok(())
    }
}
#[cfg(unix)]
fn main() -> std::process::ExitCode {
    match unix::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Owned edit fixture could not run.");
            std::process::ExitCode::FAILURE
        }
    }
}
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
