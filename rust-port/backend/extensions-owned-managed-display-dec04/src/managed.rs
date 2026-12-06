//! Shape validation only. No artifact URL is used as a location or output.
use super::{Manifest, command, file_path, lowerhex, urlish};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "lowercase", tag = "type")]
pub(super) enum Install {
    Binary { artifacts: Vec<Binary> },
    Bundle { artifacts: Vec<Bundle> },
    Conda { artifacts: Vec<Conda> },
}
#[derive(Clone, Copy, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum Platform {
    Win32,
    Darwin,
    Linux,
}
#[derive(Clone, Copy, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum Arch {
    X64,
    Arm64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binary {
    platform: Platform,
    arch: Arch,
    url: String,
    sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bundle {
    platform: Platform,
    arch: Arch,
    url: String,
    sha256: String,
    commands: Vec<ToolCommand>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Conda {
    platform: Platform,
    arch: Arch,
    subdir: String,
    lock_url: String,
    lock_sha256: String,
    commands: Vec<ToolCommand>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolCommand {
    command: String,
    path: String,
}
fn conda_subdir(platform: Platform, arch: Arch) -> Option<&'static str> {
    match (platform, arch) {
        (Platform::Win32, _) => Some("win-64"),
        (Platform::Darwin, Arch::X64) => Some("osx-64"),
        (Platform::Darwin, Arch::Arm64) => Some("osx-arm64"),
        (Platform::Linux, Arch::X64) => Some("linux-64"),
        (Platform::Linux, Arch::Arm64) => Some("linux-aarch64"),
    }
}
pub(super) fn normalize(command: &str) -> String {
    let name = command.to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(base) = name.strip_suffix(suffix) {
            return base.to_owned();
        }
    }
    name
}
pub(super) fn reserved(command: &str) -> bool {
    matches!(
        command,
        "bash"
            | "cmd"
            | "git"
            | "node"
            | "npm"
            | "npx"
            | "powershell"
            | "pwsh"
            | "python"
            | "python3"
            | "rel-ai-mcp"
            | "rel-ai-mcp-http"
            | "relai-extension"
            | "relai-mcp-config"
            | "sh"
            | "zsh"
    )
}
impl Install {
    pub(super) fn matches_manifest(&self, manifest: &Manifest) -> bool {
        let Some(entrypoint) = manifest.entrypoints.command.as_deref() else {
            return false;
        };
        let atoms = match self {
            Self::Binary { artifacts } => {
                let n = normalize(entrypoint);
                if n.is_empty() || reserved(&n) {
                    return false;
                }
                artifacts
                    .iter()
                    .map(|a| (a.platform, a.arch, a.url.as_str(), a.sha256.as_str(), None))
                    .collect::<Vec<_>>()
            }
            Self::Bundle { artifacts } => artifacts
                .iter()
                .map(|a| {
                    (
                        a.platform,
                        a.arch,
                        a.url.as_str(),
                        a.sha256.as_str(),
                        Some(&a.commands),
                    )
                })
                .collect(),
            Self::Conda { artifacts } => {
                if !artifacts
                    .iter()
                    .all(|a| conda_subdir(a.platform, a.arch) == Some(a.subdir.as_str()))
                {
                    return false;
                }
                artifacts
                    .iter()
                    .map(|a| {
                        (
                            a.platform,
                            a.arch,
                            a.lock_url.as_str(),
                            a.lock_sha256.as_str(),
                            Some(&a.commands),
                        )
                    })
                    .collect()
            }
        };
        if !(1..=12).contains(&atoms.len()) {
            return false;
        }
        let mut targets = BTreeSet::new();
        let mut first = None;
        for (platform, arch, url, sha, commands) in atoms {
            if !targets.insert((platform, arch)) || !urlish(url) || !lowerhex(sha, 64) {
                return false;
            }
            if let Some(commands) = commands {
                if !(1..=20).contains(&commands.len())
                    || !commands.iter().any(|item| item.command == entrypoint)
                {
                    return false;
                }
                let mut names = BTreeSet::new();
                for item in commands {
                    if !command(&item.command)
                        || !file_path(&item.path)
                        || !manifest.requires.commands.contains(&item.command)
                    {
                        return false;
                    }
                    let norm = normalize(&item.command);
                    let leaf = item.path.rsplit('/').next().unwrap_or("");
                    if norm.is_empty()
                        || reserved(&norm)
                        || normalize(leaf) != norm
                        || !names.insert(norm)
                    {
                        return false;
                    }
                }
                if first.as_ref().is_some_and(|f| *f != names) {
                    return false;
                }
                first = Some(names);
            }
        }
        true
    }
}
pub(super) fn canonical_commit_time(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 24
        || [4, 7, 10, 13, 16, 19, 23]
            .into_iter()
            .zip(*b"--T::.Z")
            .any(|(i, c)| b[i] != c)
        || b.iter()
            .enumerate()
            .any(|(i, c)| ![4, 7, 10, 13, 16, 19, 23].contains(&i) && !c.is_ascii_digit())
    {
        return false;
    }
    let n = |i: usize, j: usize| s[i..j].parse::<u16>().unwrap_or(0);
    let y = n(0, 4);
    let m = n(5, 7);
    let days = match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    y > 0 && (1..=days).contains(&n(8, 10)) && n(11, 13) < 24 && n(14, 16) < 60 && n(17, 19) < 60
}
