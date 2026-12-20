//! The private, one-shot worktree observation of an already admitted Git-dependent operation.
//! No tool argv, shell, path selector, Git environment or public Exec receipt.
//! The surrounding command lease owns cancellation and process-group drain.
use super::{DENIED, Grant, INVALID, Request, identity};
use crate::search_whole::{bounded_git_output, git_not_repository};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Unit {
    action: String,
    coordinator: String,
    workspace: String,
    work_id: Option<String>,
    git_identity: [String; 2],
    host: Grant,
}

pub(super) struct Admission {
    coordinator: String,
    executable: PathBuf,
    binary: File,
    stamp: (u64, u64, i64, i64),
}

fn stamp(meta: &fs::Metadata) -> (u64, u64, i64, i64) {
    (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
}

pub(super) fn admit(arguments: Value) -> Result<(Request, Admission), &'static str> {
    admit_unit(arguments, false)
}

pub(super) fn admit_edit(arguments: Value) -> Result<(Request, Admission), &'static str> {
    admit_unit(arguments, true)
}

fn admit_unit(arguments: Value, edit: bool) -> Result<(Request, Admission), &'static str> {
    let mut unit: Unit = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    let action = unit.action.as_str();
    let allowed = if edit {
        action == "edit-worktree"
    } else {
        matches!(action, "push-worktree" | "commit-worktree" | "draft-pr-worktree")
    };
    if !allowed
        || !super::super::uuid(&unit.coordinator)
        || unit.host.root_identity != unit.host.cwd_identity
        || !unit.host.environment.is_empty()
        || unit.host.deadline_at_ms.is_none()
    {
        return Err(DENIED);
    }
    // Only the service's ordinary Git resolver may select the executable.
    // Pin it before Ready, then spawn via the still-held descriptor after Go.
    let git = unit.host.git.as_mut().ok_or(DENIED)?;
    let executable = PathBuf::from(&git.executable);
    if !executable.is_absolute() || !git.hooks_path.is_absolute() {
        return Err(DENIED);
    }
    let binary = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH)
        .open(&executable)
        .map_err(|_| DENIED)?;
    let meta = binary.metadata().map_err(|_| DENIED)?;
    if !meta.is_file()
        || meta.mode() & 0o111 == 0
        || unit.git_identity != [meta.dev().to_string(), meta.ino().to_string()]
    {
        return Err(DENIED);
    }
    git.executable = format!("/proc/{}/fd/{}", std::process::id(), binary.as_raw_fd());
    let request = Request {
        workspace: unit.workspace,
        work_id: unit.work_id,
        command: None,
        executable: Some("git".into()),
        argv: vec!["rev-parse".into(), "--is-inside-work-tree".into()],
        cwd: ".".into(),
        container_image: None,
        host: unit.host,
    };
    request.check()?;
    Ok((
        request,
        Admission {
            coordinator: unit.coordinator,
            executable,
            binary,
            stamp: stamp(&meta),
        },
    ))
}

fn classify(output: &Output) -> Result<&'static str, &'static str> {
    if output.status.success() && output.stdout == b"true\n" {
        Ok("inside")
    } else if (output.status.success() && output.stdout == b"false\n") || git_not_repository(output)
    {
        Ok("not-inside")
    } else {
        // No operational error, signal or unexpected response is a valid no.
        Err(DENIED)
    }
}

impl Admission {
    fn verify(&self, request: &Request, root: &Path) -> Result<(), &'static str> {
        if identity(&File::open(root).map_err(|_| DENIED)?)? != request.host.root_identity
            || stamp(&self.binary.metadata().map_err(|_| DENIED)?) != self.stamp
            || stamp(&fs::metadata(&self.executable).map_err(|_| DENIED)?) != self.stamp
        {
            return Err(DENIED);
        }
        Ok(())
    }

    pub(super) fn observe(
        &self,
        mut command: Command,
        request: &Request,
        root: &Path,
    ) -> Result<Value, &'static str> {
        self.verify(request, root)?;
        // Keep protected user/system Git configuration (including safe.directory).
        // Never forward per-command allowlists, credentials or GIT_* selectors.
        command
            .arg0(&self.executable)
            .env_clear()
            .env("LC_ALL", "C")
            .env("GIT_TEST_DISALLOW_ABBREVIATED_OPTIONS", "true");
        for key in ["HOME", "XDG_CONFIG_HOME", "PATH"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let output = bounded_git_output(command, Instant::now() + Duration::from_secs(30), 32)
            .map_err(|_| DENIED)?;
        self.verify(request, root)?;
        Ok(
            json!({"coordinator":self.coordinator,"rootIdentity":request.host.root_identity,
            "worktree":classify(&output)?}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COORDINATOR: &str = "01234567-89ab-cdef-0123-456789abcdef";

    fn unit(root: &Path) -> Value {
        let git = fs::metadata("/usr/bin/git").unwrap();
        let root_id = identity(&File::open(root).unwrap()).unwrap();
        json!({
            "action":"push-worktree","coordinator":COORDINATOR,"workspace":"p",
            "gitIdentity":[git.dev().to_string(),git.ino().to_string()],
            "host":{"workspaceAlias":"p","rootIdentity":root_id,"cwdIdentity":root_id,
                "git":{"executable":"/usr/bin/git","hooksPath":root.join("disabled")},
                "environment":{},"deadlineAtMs":u64::MAX}
        })
    }

    fn launch(root: &Path, value: Value) -> Result<Value, &'static str> {
        let (request, admission) = if value["action"] == "edit-worktree" {
            admit_edit(value)?
        } else {
            admit(value)?
        };
        let config = json!({"workspaces":{"p":{"path":root}}});
        request.launch(&config, Some(&admission), &mut || Ok(()))
    }

    #[test]
    fn edit_worktree_cannot_enter_the_publish_unit() {
        let temp = tempfile::tempdir().unwrap();
        let publish = unit(temp.path());
        let mut edit = publish.clone();
        edit["action"] = json!("edit-worktree");
        assert!(admit(edit.clone()).is_err());
        assert!(admit_edit(publish).is_err());
        assert!(admit_edit(edit.clone()).is_ok());
        edit["argv"] = json!(["status"]);
        assert!(admit_edit(edit).is_err());
    }

    #[test]
    fn push_worktree_uses_fixed_git_and_rejects_foreign_scope_or_selectors() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for field in [
            "cwd",
            "argv",
            "command",
            "executable",
            "env",
            "containerImage",
        ] {
            let mut changed = unit(root);
            changed[field] = json!("not an owner field");
            assert!(admit(changed).is_err());
        }
        for selector in [
            "GIT_DIR",
            "Git_Work_Tree",
            "GIT_CONFIG_COUNT",
            "PATH",
            "HOME",
            "REL_AI_MCP_GIT",
        ] {
            let mut changed = unit(root);
            changed["host"]["environment"][selector] = json!("/untrusted");
            assert!(admit(changed).is_err());
        }
        let mut changed = unit(root);
        let actual = fs::metadata("/usr/bin/git").unwrap().ino();
        changed["gitIdentity"][1] = json!(actual.wrapping_add(1).to_string());
        assert!(admit(changed).is_err());
        let mut changed = unit(root);
        changed["host"]["deadlineAtMs"] = json!(1);
        assert_eq!(launch(root, changed).unwrap_err(), "TIMEOUT");
        let foreign = tempfile::tempdir().unwrap();
        assert!(launch(foreign.path(), unit(root)).is_err());
        let (exec, probe) = admit(unit(root)).unwrap();
        let config = json!({"workspaces":{"p":{"path":root}}});
        assert_eq!(
            exec.launch(&config, Some(&probe), &mut || Err("CANCELLED"))
                .unwrap_err(),
            "CANCELLED"
        );
    }

    #[test]
    fn push_worktree_distinguishes_linked_nested_bare_unrelated_and_bad_config() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let repo = root.join("repo");
        let nested = repo.join("inside");
        let linked = root.join("linked");
        let bare = root.join("bare");
        for path in [&repo, &bare] {
            let mut git = Command::new("/usr/bin/git");
            git.env_clear()
                .env("HOME", root)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(["init", "--template="]);
            if path == &bare {
                git.arg("--bare");
            }
            assert!(git.arg(path).output().unwrap().status.success());
        }
        fs::create_dir(&nested).unwrap();
        fs::create_dir(&linked).unwrap();
        let admin = repo.join(".git/worktrees/linked");
        fs::create_dir_all(&admin).unwrap();
        fs::write(admin.join("HEAD"), "ref: refs/heads/linked\n").unwrap();
        fs::write(admin.join("commondir"), "../..\n").unwrap();
        fs::write(admin.join("gitdir"), format!("{}/.git\n", linked.display())).unwrap();
        fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        for action in ["push-worktree", "commit-worktree", "draft-pr-worktree", "edit-worktree"] {
            for (path, result) in [
                (repo.as_path(), "inside"),
                (&nested, "inside"),
                (&linked, "inside"),
                (&bare, "not-inside"),
                (root, "not-inside"),
            ] {
                let mut input = unit(path);
                input["action"] = json!(action);
                let verdict = launch(path, input).unwrap();
                assert_eq!(verdict["worktree"], result);
                assert_eq!(verdict["coordinator"], COORDINATOR);
            }
        }
        fs::write(repo.join(".git/config"), "[broken config").unwrap();
        for action in ["push-worktree", "commit-worktree", "draft-pr-worktree", "edit-worktree"] {
            let mut input = unit(&repo);
            input["action"] = json!(action);
            assert!(launch(&repo, input).is_err());
        }
    }
}
