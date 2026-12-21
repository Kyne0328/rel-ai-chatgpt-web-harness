use super::{DENIED, Grant, INVALID, Request};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) const STALE: &str = "EDIT_PATCH_STALE";
const MAX_INPUT: usize = 50 * 1024 * 1024;
// The original patch plus complete UTF-8 replacement expansion of the
// bounded Git inspection. This is data on stdin, not an MCP envelope.
const MAX_TARGET_BYTES: usize = MAX_INPUT + 3 * 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TargetFrame {
    target_bytes: usize,
    target_sha256: String,
    stamp: String,
}

struct Targets {
    paths: String,
    stamp: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Unit {
    action: String,
    coordinator: String,
    workspace: String,
    work_id: Option<String>,
    git_identity: [String; 2],
    input_bytes: usize,
    input_sha256: String,
    targets: Option<TargetFrame>,
    host: Grant,
}

pub(super) struct Admission {
    executable: PathBuf,
    binary: File,
    binary_stamp: String,
    input: File,
    targets: Option<Targets>,
}

fn digest_shape(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn stamp(m: &Metadata) -> String {
    let ns = |seconds, fractional| i128::from(seconds) * 1_000_000_000 + i128::from(fractional);
    format!(
        "{}/{}/{}/{}/{}/{}",
        m.dev(),
        m.ino(),
        m.mode(),
        m.size(),
        ns(m.mtime(), m.mtime_nsec()),
        ns(m.ctime(), m.ctime_nsec())
    )
}

fn valid_path(s: &str) -> bool {
    !s.is_empty()
        && !s.contains('\0')
        && s.split('/').all(|p| !matches!(p, "" | "." | ".." | ".git"))
        && Path::new(s)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn target_stamp<'a>(
    root: &Path,
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<String, &'static str> {
    let mut hash = Sha256::new();
    for label in paths {
        if !valid_path(label) {
            return Err(DENIED);
        }
        let mut current = root.to_owned();
        // The ordered closure covers the lexical parents, resolved
        // parent/leaf identity, and the first missing component.
        hash.update(label.as_bytes());
        hash.update(b"\0");
        for component in Path::new(label).components() {
            current.push(component);
            match fs::symlink_metadata(&current) {
                Ok(meta) => {
                    let resolved = current.canonicalize().map_err(|_| STALE)?;
                    let relative = resolved.strip_prefix(root).map_err(|_| STALE)?;
                    let relative = relative.to_str().ok_or(STALE)?;
                    hash.update(stamp(&meta));
                    hash.update(b"\0");
                    hash.update(relative.as_bytes());
                    hash.update(b"\0");
                    hash.update(stamp(&fs::metadata(&current).map_err(|_| STALE)?));
                    hash.update(b"\0");
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    hash.update(b"absent\0");
                    break;
                }
                Err(_) => return Err(STALE),
            }
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn sealed_input(mut input: impl Read, bytes: usize, expected: &str) -> Result<File, &'static str> {
    if !(1..=MAX_INPUT).contains(&bytes) || !digest_shape(expected) {
        return Err(INVALID);
    }
    // SAFETY: the name is a closed C string and a successful fd has one owner.
    let fd = unsafe {
        libc::memfd_create(
            c"relai-edit-patch".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return Err(DENIED);
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    let mut hash = Sha256::new();
    let mut remaining = bytes;
    let mut buffer = [0; 32 * 1024];
    while remaining > 0 {
        let want = remaining.min(buffer.len());
        input.read_exact(&mut buffer[..want]).map_err(|_| INVALID)?;
        remaining -= want;
        hash.update(&buffer[..want]);
        file.write_all(&buffer[..want]).map_err(|_| DENIED)?;
    }
    if format!("{:x}", hash.finalize()) != expected {
        return Err(INVALID);
    }
    // No writable aliases or pathname escape. Git receives the verified bytes
    // via its own stdin, not via the authenticated control socket.
    if unsafe {
        libc::fcntl(
            fd,
            libc::F_ADD_SEALS,
            libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL,
        )
    } != 0
    {
        return Err(DENIED);
    }
    file.rewind().map_err(|_| DENIED)?;
    Ok(file)
}

fn read_targets(mut input: impl Read, frame: TargetFrame) -> Result<Targets, &'static str> {
    if !(2..=MAX_TARGET_BYTES).contains(&frame.target_bytes)
        || !digest_shape(&frame.target_sha256)
        || !digest_shape(&frame.stamp)
    {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(frame.target_bytes)
        .map_err(|_| DENIED)?;
    bytes.resize(frame.target_bytes, 0);
    input.read_exact(&mut bytes).map_err(|_| INVALID)?;
    if format!("{:x}", Sha256::digest(&bytes)) != frame.target_sha256 {
        return Err(INVALID);
    }
    let paths = String::from_utf8(bytes).map_err(|_| INVALID)?;
    if !paths.ends_with('\0') || paths.split_terminator('\0').any(|p| !valid_path(p)) {
        return Err(INVALID);
    }
    Ok(Targets {
        paths,
        stamp: frame.stamp,
    })
}

fn unsafe_git_environment_key(key: &str) -> bool {
    // Explicitly allowed global/system config remains a protected config
    // source, as in stock. Never let structural selectors replace the
    // authenticated worktree or inject command-level config.
    matches!(
        key,
        "GIT_DIR"
            | "GIT_WORK_TREE"
            | "GIT_COMMON_DIR"
            | "GIT_INDEX_FILE"
            | "GIT_OBJECT_DIRECTORY"
            | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
            | "GIT_NAMESPACE"
            | "GIT_CEILING_DIRECTORIES"
            | "GIT_DISCOVERY_ACROSS_FILESYSTEM"
            | "GIT_CONFIG"
            | "GIT_CONFIG_COUNT"
            | "GIT_CONFIG_PARAMETERS"
    ) || key.starts_with("GIT_CONFIG_KEY_")
        || key.starts_with("GIT_CONFIG_VALUE_")
        || key.starts_with("LD_")
        || key.starts_with("DYLD_")
}

pub(super) fn admitted_action(action: &str) -> bool {
    matches!(action, "edit-patch-check" | "edit-patch-apply")
}

pub(super) fn admit(
    arguments: Value,
    mut input: impl Read,
) -> Result<(Request, Admission), &'static str> {
    let mut unit: Unit = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    let apply = unit.action == "edit-patch-apply";
    if !admitted_action(&unit.action)
        || apply != unit.targets.is_some()
        || !super::super::uuid(&unit.coordinator)
        || unit.host.root_identity != unit.host.cwd_identity
        || unit.host.deadline_at_ms.is_none()
        // The host provides the standard filtered process environment, never
        // ambient Rust startup state or any user-supplied Exec env options.
        || unit.host.environment.keys().any(|key| unsafe_git_environment_key(key))
    {
        return Err(DENIED);
    }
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
    let argv = if apply {
        &["apply", "-"][..]
    } else {
        &[
            "apply",
            "--check",
            "--numstat",
            "-z",
            "--summary",
            "--recount",
            "-",
        ][..]
    };
    let request = Request {
        workspace: unit.workspace,
        work_id: unit.work_id,
        command: None,
        executable: Some("git".into()),
        argv: argv.iter().map(|v| (*v).to_owned()).collect(),
        cwd: ".".into(),
        container_image: None,
        host: unit.host,
    };
    request.check()?;
    let file = sealed_input(&mut input, unit.input_bytes, &unit.input_sha256)?;
    let targets = unit
        .targets
        .map(|frame| read_targets(&mut input, frame))
        .transpose()?;
    // No extra bytes qualify as either patch data or target authority.
    if input.read(&mut [0]).map_err(|_| INVALID)? != 0 {
        return Err(INVALID);
    }
    Ok((
        request,
        Admission {
            executable,
            binary,
            binary_stamp: stamp(&meta),
            input: file,
            targets,
        },
    ))
}

impl Admission {
    pub(super) fn bind(&self, command: &mut Command, root: &Path) -> Result<(), &'static str> {
        if stamp(&self.binary.metadata().map_err(|_| DENIED)?) != self.binary_stamp
            || stamp(&fs::metadata(&self.executable).map_err(|_| DENIED)?) != self.binary_stamp
        {
            return Err(STALE);
        }
        if let Some(targets) = &self.targets {
            if target_stamp(root, targets.paths.split_terminator('\0'))? != targets.stamp {
                return Err(STALE);
            }
        }
        command
            .arg0(&self.executable)
            .stdin(Stdio::from(self.input.try_clone().map_err(|_| DENIED)?));
        // Request::plan already installed the filtered environment. Never
        // overwrite it from the canonical owner's bootstrap environment.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PATCH: &str = "--- a/target.txt\n+++ b/target.txt\n@@ -1 +1 @@\n-before\n+after\n";

    fn digest(s: &str) -> String {
        format!("{:x}", Sha256::digest(s.as_bytes()))
    }

    fn unit(root: &Path, action: &str, targets: Value) -> Value {
        let gid = fs::metadata("/usr/bin/git").unwrap();
        let root_identity = super::super::identity(&File::open(root).unwrap()).unwrap();
        json!({"action":action,"coordinator":"01234567-89ab-cdef-0123-456789abcdef","workspace":"fixture",
            "gitIdentity":[gid.dev().to_string(),gid.ino().to_string()],
            "host":{"workspaceAlias":"fixture","rootIdentity":root_identity,"cwdIdentity":root_identity,
                "environment":{},"git":{"executable":"/usr/bin/git","hooksPath":root.join("no-hooks")},
                "deadlineAtMs":u64::MAX},"inputBytes":PATCH.len(),"inputSha256":digest(PATCH),"targets":targets})
    }

    fn git(root: &Path, args: &[&str]) {
        let result = Command::new("/usr/bin/git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "git fixture creation failed");
    }

    #[test]
    fn owned_bytes_bound_before_ready() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let original = unit(root, "edit-patch-check", Value::Null);
        for input in ["", "wrong", &format!("{PATCH}x")] {
            assert!(admit(original.clone(), input.as_bytes()).is_err());
        }
        for key in ["argv", "executable", "cwd", "environment"] {
            let mut extra = original.clone();
            extra[key] = json!("unexpected");
            assert!(admit(extra, PATCH.as_bytes()).is_err());
        }
        let mut altered = original.clone();
        altered["inputSha256"] = json!(digest("other"));
        assert!(admit(altered, PATCH.as_bytes()).is_err());
        assert!(
            admit(
                unit(root, "edit-patch-apply", Value::Null),
                PATCH.as_bytes()
            )
            .is_err()
        );
        let (request, _owner) = admit(original, PATCH.as_bytes()).unwrap();
        assert_eq!(
            request.argv,
            [
                "apply",
                "--check",
                "--numstat",
                "-z",
                "--summary",
                "--recount",
                "-"
            ]
        );
    }

    #[test]
    fn preserves_trusted_filtered_environment_rejects_structural_selectors() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut original = unit(root, "edit-patch-check", Value::Null);
        original["host"]["environment"] = json!({
            "HOME": root.join("synthetic-home"),
            "PATH": "/usr/bin:/bin:/fixture/extension-approved-path",
            "TMPDIR": root.join("synthetic-tmp"),
            "GIT_EXEC_PATH": "/usr/lib/git-core",
            "GIT_CONFIG_GLOBAL": root.join("inert-global.gitconfig"),
            "REL_AI_MCP": "1",
            "RELAI_TEST_EXPLICIT": "fixture"
        });
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "LD_PRELOAD",
        ] {
            let mut unsafe_unit = original.clone();
            unsafe_unit["host"]["environment"][key] = json!("denied");
            assert!(admit(unsafe_unit, PATCH.as_bytes()).is_err(), "{key}");
        }
        let (request, owner) = admit(original, PATCH.as_bytes()).unwrap();
        let mut command = request.plan("").unwrap();
        owner.bind(&mut command, root).unwrap();
        let env: std::collections::BTreeMap<_, _> = command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.unwrap().to_string_lossy().into_owned(),
                )
            })
            .collect();
        assert_eq!(env, request.host.environment);
        assert!(!env.contains_key("XDG_CONFIG_HOME"));
        assert!(command.get_args().any(|arg| arg == "core.fsmonitor=false"));
    }

    #[test]
    fn target_stream_requires_exact_length_digest_shape_and_end() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let labels = "target.txt\0second.txt\0";
        let bytes = format!("{PATCH}{labels}");
        let grant = json!({"targetBytes": labels.len(), "targetSha256": digest(labels), "stamp": "1".repeat(64)});
        let original = unit(root, "edit-patch-apply", grant);
        assert!(admit(original.clone(), bytes.as_bytes()).is_ok());
        for bad in [
            format!("{bytes}trailing"),
            format!("{PATCH}target.txt\0"),
            format!("{PATCH}wrong!.txt\0second.txt\0"),
        ] {
            assert!(admit(original.clone(), bad.as_bytes()).is_err());
        }
        for bad_labels in ["../target.txt\0", "target.txt", "target.txt\0\0"] {
            let bad_input = format!("{PATCH}{bad_labels}");
            let grant = json!({"targetBytes":bad_labels.len(),"targetSha256":digest(bad_labels),"stamp":"1".repeat(64)});
            assert!(admit(unit(root, "edit-patch-apply", grant), bad_input.as_bytes()).is_err());
        }
    }

    #[test]
    fn linked_worktree_refuses_stale_targets_and_applies_only_admitted_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("primary");
        let linked = temp.path().join("linked");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "--template="]);
        fs::write(root.join("target.txt"), "before\n").unwrap();
        git(&root, &["add", "target.txt"]);
        git(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-m",
                "inert seed",
            ],
        );
        git(
            &root,
            &[
                "worktree",
                "add",
                "-b",
                "edit-fixture",
                linked.to_str().unwrap(),
            ],
        );
        assert!(linked.join(".git").is_file());
        let config = json!({"workspaces":{"fixture":{"path":linked}}});
        let (check, proof) = admit(
            unit(&linked, "edit-patch-check", Value::Null),
            PATCH.as_bytes(),
        )
        .unwrap();
        let result = check
            .launch_with_patch(&config, None, Some(&proof), &mut || Ok(()))
            .unwrap();
        assert_eq!(result["exitCode"], 0);
        assert_eq!(
            fs::read_to_string(linked.join("target.txt")).unwrap(),
            "before\n"
        );

        let labels = "target.txt\0";
        let input = format!("{PATCH}{labels}");
        let grant = || {
            json!({"targetBytes":labels.len(),"targetSha256":digest(labels),
            "stamp":target_stamp(&linked,labels.split_terminator('\0')).unwrap()})
        };
        let (apply, rejected) =
            admit(unit(&linked, "edit-patch-apply", grant()), input.as_bytes()).unwrap();
        fs::write(linked.join("target.txt"), "other!\n").unwrap();
        assert_eq!(
            apply.launch_with_patch(&config, None, Some(&rejected), &mut || panic!(
                "stale effect started"
            )),
            Err(STALE)
        );
        fs::write(linked.join("target.txt"), "before\n").unwrap();
        let (apply, cancelled) =
            admit(unit(&linked, "edit-patch-apply", grant()), input.as_bytes()).unwrap();
        assert_eq!(
            apply.launch_with_patch(&config, None, Some(&cancelled), &mut || Err("CANCELLED")),
            Err("CANCELLED")
        );
        assert_eq!(
            fs::read_to_string(linked.join("target.txt")).unwrap(),
            "before\n"
        );
        let (apply, owner) =
            admit(unit(&linked, "edit-patch-apply", grant()), input.as_bytes()).unwrap();
        assert_eq!(
            apply
                .launch_with_patch(&config, None, Some(&owner), &mut || Ok(()))
                .unwrap()["exitCode"],
            0
        );
        assert_eq!(
            fs::read_to_string(linked.join("target.txt")).unwrap(),
            "after\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("target.txt")).unwrap(),
            "before\n"
        );
    }
}
