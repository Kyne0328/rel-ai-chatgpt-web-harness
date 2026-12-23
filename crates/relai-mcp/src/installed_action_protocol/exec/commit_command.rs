//! The same authenticated Commit turn selects these fixed Git commands. The
//! host still owns its index.lock, sensitive staged-file policy and publish
//! decision. Nothing in a public request can select this command channel.
use super::{
    DENIED, Grant, INVALID, Request,
    edit_patch::digest_shape,
    git_child::{PinnedGit, stamp, unsafe_git_environment_key},
    identity,
};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, RawFd},
        unix::{fs::{MetadataExt, OpenOptionsExt}, process::CommandExt},
    },
    path::PathBuf,
    process::{Command, Stdio},
};

const STALE: &str = "PUBLISH_COMMIT_STALE";
const MAX_PATH_DATA: usize = 8 * 1024 * 1024;
const MAX_INDEX_LOCATION: u64 = 16 * 1024;

// Keep this enum private and no generic Exec argv. The selected leaf paths
// are already authorized by the authenticated Commit host.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Verb {
    IndexLocation,
    RepositoryRoot,
    Add,
    Staged,
    Record,
    VerifyHead,
    ResetSelected,
    Status,
    StatusExact,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Unit {
    action: String,
    verb: Verb,
    workspace: String,
    work_id: Option<String>,
    coordinator: String,
    git_identity: [String; 2],
    host: Grant,
    target_bytes: usize,
    target_sha256: String,
    message: Option<String>,
    index: Option<IndexGrant>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IndexGrant {
    directory: PathBuf,
    directory_identity: [String; 2],
    name: String,
    lock_stamp: String,
    private_stamp: Option<String>,
}

struct Index {
    directory: File,
    lock: File,
    grant: IndexGrant,
}

pub(super) struct Admission {
    git: PinnedGit,
    index: Option<Index>,
    argv: Vec<String>,
    inherit_stdin: bool,
}

fn ordinary(meta: &fs::Metadata) -> bool {
    // SAFETY: this syscall reads the current process's credentials only.
    meta.is_file() && meta.nlink() == 1 && meta.uid() == unsafe { libc::geteuid() }
}

impl Index {
    fn open(grant: IndexGrant) -> Result<Self, &'static str> {
        let suffix = grant.name.strip_prefix("index.relai-").ok_or(STALE)?;
        if suffix.len() != 32 || !suffix.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !grant.directory.is_absolute()
            || grant.directory.canonicalize().map_err(|_| STALE)? != grant.directory
        {
            return Err(STALE);
        }
        let directory = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&grant.directory).map_err(|_| STALE)?;
        let lock = OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(grant.directory.join("index.lock")).map_err(|_| STALE)?;
        let held = Self { directory, lock, grant };
        held.verify(true)?;
        Ok(held)
    }

    fn verify(&self, before: bool) -> Result<(), &'static str> {
        if identity(&self.directory)? != self.grant.directory_identity
            || identity(&File::open(&self.grant.directory).map_err(|_| STALE)?)?
                != self.grant.directory_identity
            || self.grant.directory.canonicalize().map_err(|_| STALE)? != self.grant.directory
        {
            return Err(STALE);
        }
        for meta in [
            self.lock.metadata().map_err(|_| STALE)?,
            fs::symlink_metadata(self.grant.directory.join("index.lock")).map_err(|_| STALE)?,
        ] {
            if !ordinary(&meta) || stamp(&meta) != self.grant.lock_stamp {
                return Err(STALE);
            }
        }
        let current = match fs::symlink_metadata(self.grant.directory.join(&self.grant.name)) {
            Ok(meta) if ordinary(&meta) => Some(stamp(&meta)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            _ => return Err(STALE),
        };
        if before && current != self.grant.private_stamp {
            return Err(STALE);
        }
        Ok(())
    }

    // This is a real Git observation in the selected pinned cwd, not a
    // workspace-prefix guess. For linked worktrees the index belongs to a
    // different directory. No private index override is visible to this
    // child, and the same fixed Git binary and protected config are used.
    fn git_location(&self, req: &Request, git: &PinnedGit, cwd: RawFd) -> Result<(), &'static str> {
        let mut command = req.plan("")?;
        git.bind(&mut command)?;
        command
            .args(["rev-parse", "--git-path", "index"])
            .current_dir(format!("/proc/self/fd/{cwd}"))
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = command.spawn().map_err(|_| STALE)?;
        let mut bytes = Vec::new();
        // Close the bounded output before waiting, even when Git fails.
        let read = child.stdout.take().ok_or(STALE)?
            .take(MAX_INDEX_LOCATION + 1).read_to_end(&mut bytes);
        let status = child.wait().map_err(|_| "PROCESS_TERMINATION_UNCERTAIN")?;
        if read.is_err() || !status.success() || bytes.len() as u64 > MAX_INDEX_LOCATION {
            return Err(STALE);
        }
        let value = std::str::from_utf8(bytes.strip_suffix(b"\n").ok_or(STALE)?)
            .map_err(|_| STALE)?;
        let selected = PathBuf::from(format!("/proc/self/fd/{cwd}")).join(value);
        if selected.file_name().and_then(|name| name.to_str()) != Some("index")
            || selected.parent().ok_or(STALE)?.canonicalize().map_err(|_| STALE)? != self.grant.directory
        {
            return Err(STALE);
        }
        Ok(())
    }

    fn bind(&self, command: &mut Command) {
        let fd = self.directory.as_raw_fd();
        // Git creates <index>.lock and renames it over <index>. Give Git the
        // held directory, not a leaf fd that would break those operations.
        command.env("GIT_INDEX_FILE", format!("/proc/self/fd/{fd}/{}", self.grant.name));
        // SAFETY: the owned descriptor remains live across spawn and fcntl
        // is async-signal-safe. Do not inherit the control socket or real lock.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    Err(io::Error::last_os_error())
                } else { Ok(()) }
            });
        }
    }
}

fn read_paths(mut input: impl Read, count: usize, expected: &str) -> Result<String, &'static str> {
    if count > MAX_PATH_DATA || !digest_shape(expected) {
        return Err(INVALID);
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(count).map_err(|_| DENIED)?;
    buf.resize(count, 0);
    input.read_exact(&mut buf).map_err(|_| INVALID)?;
    if input.read(&mut [0]).map_err(|_| INVALID)? != 0
        || format!("{:x}", Sha256::digest(&buf)) != expected
    {
        return Err(INVALID);
    }
    let paths = String::from_utf8(buf).map_err(|_| INVALID)?;
    if !paths.is_empty() && !paths.ends_with('\0') {
        return Err(INVALID);
    }
    let mut seen = HashSet::new();
    for label in paths.split_terminator('\0') {
        if label.encode_utf16().count() > 512 || label.contains([':', '\\'])
            || label.split('/').any(|part| matches!(part, "" | ".." | ".git"))
            || !seen.insert(label)
        {
            return Err(INVALID);
        }
    }
    Ok(paths)
}

fn fixed_args(verb: Verb, paths: &str, message: Option<String>) -> Result<Vec<String>, &'static str> {
    let scoped = !paths.is_empty();
    let mut argv: Vec<String> = match verb {
        Verb::IndexLocation if !scoped => vec!["rev-parse", "--git-path", "index"],
        Verb::RepositoryRoot if !scoped => vec!["rev-parse", "--show-toplevel"],
        Verb::VerifyHead if !scoped => vec!["rev-parse", "--verify", "HEAD"],
        Verb::Status if !scoped => vec![
            "--no-optional-locks", "status", "--porcelain=v2", "-z", "--branch",
            "--untracked-files=normal",
        ],
        // Only already-resolved literal leaves, with the same 100-per-turn
        // bound as Commit's existing exact recovery. No directory scope.
        Verb::StatusExact if scoped
            && paths.split_terminator('\0').count() <= 100
            && !paths.split_terminator('\0').any(|label| label.split('/').any(|part| part == ".")) => vec![
                "--no-optional-locks", "status", "--porcelain=v1", "-z", "--branch",
                "--untracked-files=all",
            ],
        Verb::Add if !scoped => vec!["add", "-A"],
        Verb::Add => vec!["add"],
        Verb::Staged => vec!["diff", "--cached", "--name-only", "-z"],
        Verb::Record if scoped => vec!["commit", "--only", "-m"],
        Verb::Record => vec!["commit", "-m"],
        Verb::ResetSelected if scoped => vec!["reset", "--quiet", "HEAD"],
        _ => return Err(INVALID),
    }.into_iter().map(str::to_owned).collect();
    match (verb, message) {
        (Verb::Record, Some(message)) if !message.trim().is_empty() && !message.contains('\0')
            && message.encode_utf16().count() <= 4000 => argv.push(message),
        (Verb::Record, _) | (_, Some(_)) => return Err(INVALID),
        _ => {},
    }
    if scoped {
        argv.push("--".into());
        argv.extend(paths.split_terminator('\0').map(|name| format!(":(literal){name}")));
    }
    Ok(argv)
}

pub(super) fn admit(arguments: Value, input: impl Read) -> Result<(Request, Admission), &'static str> {
    let mut unit: Unit = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    let uses_index = matches!(unit.verb, Verb::Add | Verb::Staged | Verb::Record | Verb::ResetSelected);
    if unit.action != "commit-command" || !super::super::uuid(&unit.coordinator)
        || unit.host.root_identity != unit.host.cwd_identity || unit.host.deadline_at_ms.is_none()
        || uses_index != unit.index.is_some()
        || unit.host.environment.keys().any(|key| unsafe_git_environment_key(key))
    {
        return Err(DENIED);
    }
    let git = PinnedGit::new(&mut unit.host, &unit.git_identity, STALE)?;
    let request = Request {
        workspace: unit.workspace,
        work_id: unit.work_id,
        command: None,
        executable: Some("git".into()),
        // Arguments are made by this typed action, not the public Exec parser.
        argv: Vec::new(),
        cwd: ".".into(),
        container_image: None,
        host: unit.host,
    };
    request.check()?;
    let argv = fixed_args(unit.verb, &read_paths(input, unit.target_bytes, &unit.target_sha256)?, unit.message)?;
    let index = unit.index.map(Index::open).transpose()?;
    Ok((request, Admission { git, index, argv, inherit_stdin: false }))
}

// Draft observes two local effects from the exact commit pair already
// selected by its public owner, without access to Commit's mutating verbs.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftDiffUnit {
    action: String,
    workspace: String,
    work_id: Option<String>,
    coordinator: String,
    git_identity: [String; 2],
    host: Grant,
    commits: [String; 2],
    name_only: bool,
}

fn draft_diff_args(commits: [String; 2], name_only: bool) -> Result<Vec<String>, &'static str> {
    if commits[0].len() != commits[1].len()
        || commits.iter().any(|oid| !matches!(oid.len(), 40 | 64)
            || !oid.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(INVALID);
    }
    let mut argv = vec!["diff".into()];
    if name_only {
        argv.extend(["--name-only".into(), "-z".into()]);
    }
    argv.push(format!("{}...{}", commits[0], commits[1]));
    Ok(argv)
}

pub(super) fn admit_draft_diff(arguments: Value) -> Result<(Request, Admission), &'static str> {
    let unit: DraftDiffUnit = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    if unit.action != "draft-diff" {
        return Err(DENIED);
    }
    let argv = draft_diff_args(unit.commits, unit.name_only)?;
    admit_git_observation(
        unit.workspace,
        unit.work_id,
        unit.coordinator,
        unit.git_identity,
        unit.host,
        argv,
        "DRAFT_PR_UNAVAILABLE",
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftRefUnit {
    action: String,
    workspace: String,
    work_id: Option<String>,
    coordinator: String,
    git_identity: [String; 2],
    host: Grant,
    probe: DraftRefProbe,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum DraftRefProbe {
    Current {},
    Remotes {},
    Symbolic { remote: String },
    Local { branch: LocalBase },
    Resolve { base: String, head: String },
    Cached { tracking: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum LocalBase {
    Main,
    Master,
}

fn draft_ref_args(probe: DraftRefProbe) -> Result<Vec<String>, &'static str> {
    let exact = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect();
    match probe {
        DraftRefProbe::Current {} => Ok(exact(&["rev-parse", "--abbrev-ref", "HEAD"])),
        DraftRefProbe::Remotes {} => Ok(exact(&["remote"])),
        DraftRefProbe::Symbolic { remote } => {
            if !(1..=200).contains(&remote.len())
                || remote.starts_with('-')
                || remote.contains("..")
                || !remote
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
            {
                return Err(INVALID);
            }
            Ok(exact(&[
                "symbolic-ref",
                "--quiet",
                &format!("refs/remotes/{remote}/HEAD"),
            ]))
        }
        DraftRefProbe::Local { branch } => Ok(exact(&[
            "rev-parse",
            "--verify",
            "--quiet",
            match branch {
                LocalBase::Main => "refs/heads/main",
                LocalBase::Master => "refs/heads/master",
            },
        ])),
        // A public commit-ish may contain Git revision syntax, not process
        // options. Preserve it as one argument after the fixed option boundary.
        DraftRefProbe::Resolve { base, head } => {
            if base.contains('\0') || head.contains('\0') {
                return Err(INVALID);
            }
            Ok(exact(&[
                "rev-parse",
                "--revs-only",
                "--end-of-options",
                &format!("{base}^{{commit}}"),
                &format!("{head}^{{commit}}"),
            ]))
        }
        // Only a full remote-tracking ref from the earlier symbolic
        // observation may be rechecked. Git, not a new ref-name parser,
        // determines whether that local ref and commit are present.
        DraftRefProbe::Cached { tracking }
            if !tracking.contains('\0')
                && tracking.strip_prefix("refs/remotes/").is_some_and(|tail| {
                    tail.split_once('/')
                        .is_some_and(|(remote, name)| !remote.is_empty() && !name.is_empty())
                }) =>
        {
            Ok(exact(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{tracking}^{{commit}}"),
            ]))
        }
        DraftRefProbe::Cached { .. } => Err(INVALID),
    }
}

pub(super) fn admit_draft_ref(arguments: Value) -> Result<(Request, Admission), &'static str> {
    let unit: DraftRefUnit = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    if unit.action != "draft-ref" {
        return Err(DENIED);
    }
    let argv = draft_ref_args(unit.probe)?;
    admit_git_observation(
        unit.workspace,
        unit.work_id,
        unit.coordinator,
        unit.git_identity,
        unit.host,
        argv,
        "DRAFT_PR_UNAVAILABLE",
    )
}

// The public Push coordinator asks only for configured names. This guest
// has no command, remote, URL, probe, or other caller-selected arguments.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PushRemotesUnit {
    action: String,
    workspace: String,
    work_id: Option<String>,
    coordinator: String,
    git_identity: [String; 2],
    host: Grant,
}

pub(super) fn admit_push_remotes(arguments: Value) -> Result<(Request, Admission), &'static str> {
    let unit: PushRemotesUnit = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    if unit.action != "push-remotes" {
        return Err(DENIED);
    }
    admit_git_observation(
        unit.workspace,
        unit.work_id,
        unit.coordinator,
        unit.git_identity,
        unit.host,
        draft_ref_args(DraftRefProbe::Remotes {})?,
        "PUBLISH_PUSH_UNAVAILABLE",
    )
}

// Only the configured name crosses the private control channel. Git writes
// its ordered, rewritten push destinations directly to the process host's
// bounded stdout pipe; no URL is serialized into a frame or a receipt.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PushUrlsUnit {
    action: String,
    workspace: String,
    work_id: Option<String>,
    coordinator: String,
    git_identity: [String; 2],
    host: Grant,
    remote: String,
}

pub(super) fn admit_push_urls(arguments: Value) -> Result<(Request, Admission), &'static str> {
    let unit: PushUrlsUnit = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    if unit.action != "push-urls" || !crate::live_read::push_safe_remote(&unit.remote) {
        return Err(INVALID);
    }
    admit_git_observation(
        unit.workspace,
        unit.work_id,
        unit.coordinator,
        unit.git_identity,
        unit.host,
        vec![
            "remote".into(),
            "get-url".into(),
            "--push".into(),
            "--all".into(),
            unit.remote,
        ],
        "PUBLISH_PUSH_UNAVAILABLE",
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum PushRefProbe {
    Branch,
    Head,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PushRefUnit {
    action: String,
    workspace: String,
    work_id: Option<String>,
    coordinator: String,
    git_identity: [String; 2],
    host: Grant,
    probe: PushRefProbe,
}

pub(super) fn admit_push_ref(arguments: Value) -> Result<(Request, Admission), &'static str> {
    let unit: PushRefUnit = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    if unit.action != "push-ref" {
        return Err(DENIED);
    }
    let flag = match unit.probe {
        PushRefProbe::Branch => "--abbrev-ref",
        PushRefProbe::Head => "--verify",
    };
    admit_git_observation(
        unit.workspace,
        unit.work_id,
        unit.coordinator,
        unit.git_identity,
        unit.host,
        vec!["rev-parse".into(), flag.into(), "HEAD".into()],
        "PUBLISH_PUSH_UNAVAILABLE",
    )
}

fn admit_git_observation(
    workspace: String,
    work_id: Option<String>,
    coordinator: String,
    git_identity: [String; 2],
    mut host: Grant,
    argv: Vec<String>,
    unavailable: &'static str,
) -> Result<(Request, Admission), &'static str> {
    if !super::super::uuid(&coordinator)
        || host.root_identity != host.cwd_identity
        || host.deadline_at_ms.is_none()
        || host
            .environment
            .keys()
            .any(|key| unsafe_git_environment_key(key))
    {
        return Err(DENIED);
    }
    let git = PinnedGit::new(&mut host, &git_identity, unavailable)?;
    let request = Request {
        workspace,
        work_id,
        command: None,
        executable: Some("git".into()),
        argv: Vec::new(),
        cwd: ".".into(),
        container_image: None,
        host,
    };
    request.check()?;
    Ok((
        request,
        Admission {
            git,
            index: None,
            argv,
            inherit_stdin: false,
        },
    ))
}

// The public Push owner already validated this configured remote and plain
// branch. This private guest receives only those labels and fixed flags,
// never a URL, refspec, option list, shell, or caller-supplied environment.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PushUnit {
    action: String,
    workspace: String,
    work_id: Option<String>,
    coordinator: String,
    git_identity: [String; 2],
    host: Grant,
    remote: String,
    branch: String,
    dry_run: bool,
    set_upstream: bool,
}

fn push_args(
    remote: String,
    branch: String,
    dry_run: bool,
    set_upstream: bool,
) -> Result<Vec<String>, &'static str> {
    if !crate::live_read::push_safe_remote(&remote) || !crate::live_read::push_plain_branch(&branch)
    {
        return Err(INVALID);
    }
    let mut argv = vec!["push".into()];
    if dry_run {
        argv.push("--dry-run".into());
    }
    if set_upstream {
        argv.push("--set-upstream".into());
    }
    argv.extend([remote, branch]);
    Ok(argv)
}

pub(super) fn admit_push(arguments: Value) -> Result<(Request, Admission), &'static str> {
    let mut unit: PushUnit = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    if unit.action != "push-command"
        || !super::super::uuid(&unit.coordinator)
        || unit.host.root_identity != unit.host.cwd_identity
        || unit.host.deadline_at_ms.is_none()
        || unit
            .host
            .environment
            .keys()
            .any(|key| unsafe_git_environment_key(key))
    {
        return Err(DENIED);
    }
    let argv = push_args(unit.remote, unit.branch, unit.dry_run, unit.set_upstream)?;
    let git = PinnedGit::new(
        &mut unit.host,
        &unit.git_identity,
        "PUBLISH_PUSH_UNAVAILABLE",
    )?;
    let request = Request {
        workspace: unit.workspace,
        work_id: unit.work_id,
        command: None,
        executable: Some("git".into()),
        argv: Vec::new(),
        cwd: ".".into(),
        container_image: None,
        host: unit.host,
    };
    request.check()?;
    Ok((
        request,
        Admission {
            git,
            index: None,
            argv,
            inherit_stdin: true,
        },
    ))
}

impl Admission {
    pub(super) fn bind(&self, req: &Request, command: &mut Command, cwd: RawFd) -> Result<(), &'static str> {
        self.git.bind(command)?;
        if let Some(index) = &self.index {
            index.git_location(req, &self.git, cwd)?;
            index.verify(true)?;
            index.bind(command);
        }
        command.args(&self.argv);
        if !self.inherit_stdin {
            command.stdin(Stdio::null());
        }
        Ok(())
    }

    pub(super) fn verify_after(&self, req: &Request, cwd: RawFd) -> Result<(), &'static str> {
        if let Some(index) = &self.index {
            index.git_location(req, &self.git, cwd)?;
            index.verify(false)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const GIT: &str = "/usr/bin/git";
    const NAME: &str = "index.relai-0123456789abcdef0123456789abcdef";

    fn git(root: &std::path::Path, home: &std::path::Path, args: &[&str]) -> String {
        let out = Command::new(GIT).env_clear().env("HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1").env("PATH", "/usr/bin:/bin")
            .arg("-c").arg("core.hooksPath=/dev/null")
            .arg("-c").arg("core.fsmonitor=false")
            .current_dir(root).args(args).output().unwrap();
        assert!(out.status.success(), "{:?}: {:?}", args, out.stderr);
        String::from_utf8(out.stdout).unwrap().trim_end_matches('\n').to_string()
    }

    fn unit(root: &std::path::Path, home: &std::path::Path, verb: &str,
        labels: &str, private: Value, message: Value) -> Value
    {
        let root_identity = identity(&File::open(root).unwrap()).unwrap();
        let exe = fs::metadata(GIT).unwrap();
        json!({"action":"commit-command","verb":verb,"workspace":"fixture","workId":null,
            "coordinator":"b099fbc7-6447-4e3e-a487-063f754f5b99",
            "gitIdentity":[exe.dev().to_string(),exe.ino().to_string()],
            "message":message,"index":private,"targetBytes":labels.len(),
            "targetSha256":format!("{:x}", Sha256::digest(labels.as_bytes())),
            "host":{"workspaceAlias":"fixture","workId":null,"clearRevision":null,
                "rootIdentity":root_identity,"cwdIdentity":root_identity,
                "environment":{"HOME":home,"GIT_CONFIG_NOSYSTEM":"1","PATH":"/usr/bin:/bin"},
                "git":{"executable":GIT,"hooksPath":"/dev/null"},
                "deadlineAtMs":9007199254740991_u64}})
    }

    #[test]
    fn fixed_commit_arguments_deny_unselected_argv_and_unsafe_framing() {
        assert_eq!(fixed_args(Verb::Add,"target.txt\0",None).unwrap(),
            ["add","--",":(literal)target.txt"]);
        assert_eq!(fixed_args(Verb::Record,"target.txt\0",Some("--amend".into())).unwrap(),
            ["commit","--only","-m","--amend","--",":(literal)target.txt"]);
        assert_eq!(fixed_args(Verb::Add,"",None).unwrap(), ["add","-A"]);
        assert!(fixed_args(Verb::VerifyHead,"target.txt\0",None).is_err());
        assert!(fixed_args(Verb::ResetSelected,"",None).is_err());
        for invalid in ["../sibling\0", "target.txt\0target.txt\0", "index\0\0", "index"] {
            assert!(read_paths(invalid.as_bytes(),invalid.len(),
                &format!("{:x}",Sha256::digest(invalid.as_bytes()))).is_err());
        }
        assert!(read_paths(&b"a\0trailer"[..],2,&format!("{:x}",Sha256::digest(b"a\0"))).is_err());
    }

    #[test]
    fn commit_status_only_accepts_the_normal_or_bounded_literal_forms() {
        assert_eq!(fixed_args(Verb::Status, "", None).unwrap(),
            ["--no-optional-locks", "status", "--porcelain=v2", "-z", "--branch", "--untracked-files=normal"]);
        assert_eq!(fixed_args(Verb::StatusExact, "dir/-work*.txt\0", None).unwrap(),
            ["--no-optional-locks", "status", "--porcelain=v1", "-z", "--branch", "--untracked-files=all",
             "--", ":(literal)dir/-work*.txt"]);
        let excessive: String = (0..101).map(|i| format!("file-{i}\0")).collect();
        assert!(fixed_args(Verb::Status, "file\0", None).is_err());
        assert!(fixed_args(Verb::Status, "", Some("--ignored".into())).is_err());
        for labels in ["", "dir/./file\0", excessive.as_str()] {
            assert!(fixed_args(Verb::StatusExact, labels, None).is_err());
        }
    }

    #[test]
    fn push_remote_list_is_fixed_read_only_and_pinned() {
        if !std::path::Path::new(GIT).is_file() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let base = unit(temp.path(), temp.path(), "verify-head", "", Value::Null, Value::Null);
        let frame = json!({
            "action":"push-remotes", "workspace":"fixture", "workId":null,
            "coordinator":base["coordinator"], "gitIdentity":base["gitIdentity"], "host":base["host"]
        });
        let (request, admission) = admit_push_remotes(frame.clone()).unwrap();
        assert!(request.argv.is_empty() && admission.index.is_none() && !admission.inherit_stdin);
        assert_eq!(admission.argv, ["remote"]);
        for field in ["argv", "remote", "probe", "command", "setUpstream"] {
            let mut extra = frame.clone();
            extra[field] = json!(true);
            assert!(admit_push_remotes(extra).is_err());
        }
        let mut stale = frame.clone();
        stale["gitIdentity"][1] = json!("0");
        assert!(admit_push_remotes(stale).is_err());
        let mut untrusted = frame;
        untrusted["host"]["environment"]["GIT_DIR"] = json!("/another");
        assert!(admit_push_remotes(untrusted).is_err());
    }

    #[test]
    fn push_url_probe_preserves_order_and_rechecks_the_current_local_configuration() {
        if !std::path::Path::new(GIT).is_file() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, root, &["init", "--template="]);
        git(root, root, &["remote", "add", "fixture", "local-base/one"]);
        git(root, root, &["config", "url.local-mirror/.pushInsteadOf", "local-base/"]);
        let base = unit(root, root, "verify-head", "", Value::Null, Value::Null);
        let frame = json!({
            "action":"push-urls", "workspace":"fixture", "workId":null, "remote":"fixture",
            "coordinator":base["coordinator"], "gitIdentity":base["gitIdentity"], "host":base["host"]
        });
        let observe = || {
            let (request, admission) = admit_push_urls(frame.clone()).unwrap();
            assert!(request.argv.is_empty() && admission.index.is_none() && !admission.inherit_stdin);
            assert_eq!(admission.argv, ["remote", "get-url", "--push", "--all", "fixture"]);
            let dir = File::open(root).unwrap();
            let mut command = request.plan(".").unwrap();
            admission.bind(&request, &mut command, dir.as_raw_fd()).unwrap();
            command
                .current_dir(root)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .unwrap()
        };
        let first = observe();
        assert!(first.status.success());
        assert_eq!(first.stdout, b"local-mirror/one\n");
        git(root, root, &["config", "--add", "remote.fixture.pushurl", "local-two"]);
        git(root, root, &["config", "--add", "remote.fixture.pushurl", "local-one"]);
        let multiple = observe();
        assert!(multiple.status.success());
        assert_eq!(multiple.stdout, b"local-two\nlocal-one\n");
        git(root, root, &["remote", "remove", "fixture"]);
        assert!(!observe().status.success());
        for remote in ["", "--all", "../origin", "scheme::label", "space here", "origin\n"] {
            let mut invalid = frame.clone();
            invalid["remote"] = json!(remote);
            assert!(admit_push_urls(invalid).is_err());
        }
        for field in ["argv", "command", "probe", "url", "inheritCredentials"] {
            let mut extra = frame.clone();
            extra[field] = json!(true);
            assert!(admit_push_urls(extra).is_err());
        }
        let mut stale = frame;
        stale["gitIdentity"][1] = json!("0");
        assert!(admit_push_urls(stale).is_err());
    }

    #[test]
    fn push_references_match_git_in_unborn_linked_and_detached_worktrees() {
        if !std::path::Path::new(GIT).is_file() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let primary = temp.path().join("primary");
        let linked = temp.path().join("linked");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&primary).unwrap();
        git(&primary, &home, &["init", "--initial-branch=main", "--template="]);

        let observe = |root: &std::path::Path, probe: &str, expected: Option<&str>| {
            let base = unit(root, &home, "verify-head", "", Value::Null, Value::Null);
            let frame = json!({
                "action":"push-ref", "workspace":"fixture", "workId":null,
                "coordinator":base["coordinator"], "gitIdentity":base["gitIdentity"],
                "host":base["host"], "probe":probe
            });
            let (request, admission) = admit_push_ref(frame.clone()).unwrap();
            let root_fd = File::open(root).unwrap();
            let mut command = request.plan(".").unwrap();
            admission.bind(&request, &mut command, root_fd.as_raw_fd()).unwrap();
            assert!(request.argv.is_empty() && admission.index.is_none() && !admission.inherit_stdin);
            let flag = if probe == "branch" { "--abbrev-ref" } else { "--verify" };
            assert_eq!(admission.argv, ["rev-parse", flag, "HEAD"]);
            let output = command
                .current_dir(root)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .unwrap();
            assert_eq!(output.status.success(), expected.is_some());
            if let Some(expected) = expected {
                assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
            }
            let mut alternatives = frame.clone();
            alternatives["probe"] = json!("--git-dir");
            assert!(admit_push_ref(alternatives).is_err());
            alternatives = frame.clone();
            alternatives["argv"] = json!(["rev-parse", "--verify", "other"]);
            assert!(admit_push_ref(alternatives).is_err());
            alternatives = frame;
            alternatives["host"]["cwdIdentity"] = json!(["0", "0"]);
            assert!(admit_push_ref(alternatives).is_err());
        };

        observe(&primary, "branch", None);
        observe(&primary, "head", None);
        git(&primary, &home, &["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "--allow-empty", "--no-gpg-sign", "-m", "Inert seed"]);
        let head = git(&primary, &home, &["rev-parse", "--verify", "HEAD"]);
        observe(&primary, "branch", Some("main"));
        observe(&primary, "head", Some(&head));
        git(&primary, &home, &["worktree", "add", "-b", "fixture-linked", linked.to_str().unwrap()]);
        assert!(linked.join(".git").is_file());
        observe(&linked, "branch", Some("fixture-linked"));
        observe(&linked, "head", Some(&head));
        git(&linked, &home, &["checkout", "--detach", &head]);
        // Preserve stock rev-parse's literal HEAD, not a newly inferred branch.
        observe(&linked, "branch", Some("HEAD"));
        observe(&linked, "head", Some(&head));
        assert_eq!(git(&primary, &home, &["rev-parse", "--verify", "HEAD"]), head);
    }

    #[test]
    fn push_argv_is_only_the_approved_plain_remote_and_branch() {
        assert_eq!(
            push_args("origin".into(), "feature/name".into(), false, false).unwrap(),
            ["push", "origin", "feature/name"]
        );
        assert_eq!(
            push_args("origin".into(), "main".into(), true, true).unwrap(),
            ["push", "--dry-run", "--set-upstream", "origin", "main"]
        );
        for remote in ["-origin", "https://example.invalid", "a/../b", "a b"] {
            assert!(push_args(remote.into(), "main".into(), false, false).is_err());
        }
        for branch in ["", ":main", "+HEAD:main", "a..b", "a@{1}", "--all", "a\0b"] {
            assert!(push_args("origin".into(), branch.into(), false, false).is_err());
        }
    }

    #[test]
    fn draft_ref_argv_keeps_stock_labels_and_never_interprets_options() {
        let observations = [
            (
                json!({"kind":"current"}),
                vec!["rev-parse", "--abbrev-ref", "HEAD"],
            ),
            (json!({"kind":"remotes"}), vec!["remote"]),
            (
                json!({"kind":"symbolic","remote":"test/mirror"}),
                vec!["symbolic-ref", "--quiet", "refs/remotes/test/mirror/HEAD"],
            ),
            (
                json!({"kind":"local","branch":"main"}),
                vec!["rev-parse", "--verify", "--quiet", "refs/heads/main"],
            ),
            (
                json!({"kind":"local","branch":"master"}),
                vec!["rev-parse", "--verify", "--quiet", "refs/heads/master"],
            ),
            (
                json!({"kind":"resolve","base":"topic/~1","head":"--verify"}),
                vec![
                    "rev-parse",
                    "--revs-only",
                    "--end-of-options",
                    "topic/~1^{commit}",
                    "--verify^{commit}",
                ],
            ),
            (
                json!({"kind":"resolve","base":"","head":"HEAD@{1}"}),
                vec![
                    "rev-parse",
                    "--revs-only",
                    "--end-of-options",
                    "^{commit}",
                    "HEAD@{1}^{commit}",
                ],
            ),
            (
                json!({"kind":"cached","tracking":"refs/remotes/local/branch"}),
                vec![
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "refs/remotes/local/branch^{commit}",
                ],
            ),
        ];
        for (value, expected) in observations {
            assert_eq!(
                draft_ref_args(serde_json::from_value(value).unwrap()).unwrap(),
                expected
            );
        }
        for value in [
            json!({"kind":"push"}),
            json!({"kind":"current","argv":["--all"]}),
            json!({"kind":"local","branch":"--verify"}),
        ] {
            assert!(serde_json::from_value::<DraftRefProbe>(value).is_err());
        }
        for value in [
            json!({"kind":"symbolic","remote":"-test"}),
            json!({"kind":"symbolic","remote":"a/../b"}),
            json!({"kind":"cached","tracking":"refs/heads/private"}),
            json!({"kind":"resolve","base":"a\0b","head":"HEAD"}),
        ] {
            assert!(draft_ref_args(serde_json::from_value(value).unwrap()).is_err());
        }
    }

    #[test]
    fn draft_diff_args_are_only_the_pinned_pair() {
        for n in [40, 64] {
            let a = "a".repeat(n);
            let b = "b".repeat(n);
            let range = format!("{a}...{b}");
            assert_eq!(draft_diff_args([a.clone(), b.clone()], false).unwrap(), vec!["diff", &range]);
            assert_eq!(draft_diff_args([a, b], true).unwrap(), vec!["diff", "--name-only", "-z", &range]);
        }
        assert!(draft_diff_args(["HEAD~1".into(), "HEAD".into()], false).is_err());
        assert!(draft_diff_args(["a".repeat(40), "b".repeat(64)], true).is_err());
        assert!(draft_diff_args(["a".repeat(40), "-".repeat(40)], false).is_err());
    }

    #[test]
    fn installed_commit_guest_uses_linked_index_and_never_replays() {
        if !std::path::Path::new(GIT).is_file() { return; }
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let base = temp.path().join("primary");
        let linked = temp.path().join("linked");
        fs::create_dir(&base).unwrap();
        fs::create_dir(&home).unwrap();
        git(&base,&home,&["init","--template="]);
        git(&base,&home,&["config","user.name","Fixture"]);
        git(&base,&home,&["config","user.email","fixture@example.invalid"]);
        fs::write(base.join("target.txt"),"before\n").unwrap();
        fs::write(base.join("unrelated.txt"),"saved\n").unwrap();
        git(&base,&home,&["add","--","target.txt","unrelated.txt"]);
        git(&base,&home,&["commit","-m","synthetic seed"]);
        git(&base,&home,&["worktree","add","-b","linked-test",linked.to_str().unwrap()]);
        fs::write(linked.join("target.txt"),"new target\n").unwrap();
        fs::write(linked.join("unrelated.txt"),"already staged\n").unwrap();
        git(&linked,&home,&["add","--","unrelated.txt"]);
        let index = linked.join(git(&linked,&home,&["rev-parse","--git-path","index"]));
        let parent = index.parent().unwrap().canonicalize().unwrap();
        assert!(!parent.starts_with(&linked));
        let lock_path = parent.join("index.lock");
        let lock = OpenOptions::new().create_new(true).write(true).open(&lock_path).unwrap();
        let private = parent.join(NAME);
        fs::copy(&index,&private).unwrap();
        let original = fs::read(&index).unwrap();
        let old_head = git(&linked,&home,&["rev-parse","HEAD"]);
        let config = json!({"workspaces":{"fixture":{"path":linked}}});
        let read_index = || json!({"directory":parent,
            "directoryIdentity":identity(&File::open(&parent).unwrap()).unwrap(),"name":NAME,
            "lockStamp":stamp(&lock.metadata().unwrap()),"privateStamp":stamp(&fs::metadata(&private).unwrap())});
        let labels = "target.txt\0";
        let run = |verb, message| {
            let (req, admission) = admit(unit(&linked,&home,verb,labels,read_index(),message),
                labels.as_bytes()).unwrap();
            req.launch_with_git_unit(&config,None,None,Some(&admission),&mut || Ok(()))
        };
        assert_eq!(run("add",Value::Null).unwrap()["exitCode"],0);
        assert_eq!(fs::read(&index).unwrap(),original);
        let record = || admit(unit(&linked,&home,"record",labels,read_index(),json!("one local commit")),
            labels.as_bytes()).unwrap();
        let (req, admission) = record();
        assert_eq!(req.launch_with_git_unit(&config,None,None,Some(&admission),&mut || Err("CANCELLED")),
            Err("CANCELLED"));
        assert_eq!(git(&linked,&home,&["rev-parse","HEAD"]),old_head);
        let (req, admission) = record();
        assert_eq!(req.launch_with_git_unit(&config,None,None,Some(&admission),&mut || Ok(())).unwrap()["exitCode"],0);
        assert_eq!(git(&linked,&home,&["rev-parse","HEAD^"]),old_head);
        assert_eq!(git(&linked,&home,&["show","HEAD:target.txt"]),"new target");
        assert_eq!(git(&linked,&home,&["show","HEAD:unrelated.txt"]),"saved");
        assert_eq!(git(&linked,&home,&["show",":unrelated.txt"]),"already staged");
        assert_eq!(fs::read(&index).unwrap(),original);
        assert_eq!(run("reset-selected",Value::Null).unwrap()["exitCode"],0);
        assert_eq!(fs::read(&index).unwrap(),original);
        assert_eq!(stamp(&lock.metadata().unwrap()),stamp(&fs::metadata(&lock_path).unwrap()));

        // A replaced lock is not the original transaction. Do not reach
        // the actual Git command despite its same pathname.
        let (req, admission) = record();
        fs::rename(&lock_path,parent.join("saved.lock")).unwrap();
        fs::write(&lock_path,b"other").unwrap();
        assert_eq!(req.launch_with_git_unit(&config,None,None,Some(&admission),
            &mut || panic!("replaced index lock was admitted")),Err(STALE));
    }
}
