//! Detached, pure projection of the v1.3.0 Changes index + selected file DTOs.
//! NOT an authority constructor, endpoint, repository reader or diff algorithm.
//! A trusted caller must admit the exact sealed History row, canonical principal,
//! project/collection/path and no-live-ownership state before opening a fixed
//! repository capability. It must prove the immutable ordinary tree entries,
//! exact direct parent, absence of alternate/replaced objects and Git numstat.
//! Never deserialize these input types directly from a web request.
use serde_json::{Value, json};
use sha1_smol::Sha1;
use sha2::{Digest as _, Sha256};

pub(crate) const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Identity<'a> {
    pub task: &'a str,
    pub workspace: &'a str,
    pub principal: &'a str,
}

#[derive(Clone, Copy)]
pub(crate) struct Selection<'a> {
    pub identity: Identity<'a>,
    // Opaque equality token for the already-admitted repository, not a path.
    pub repo_seal: &'a str,
    pub path: &'a str,
    pub parent: &'a str,
    pub head: &'a str,
}

// Identity-projected and previously authorized; never a raw/posted task record.
#[derive(Clone, Copy)]
pub(crate) struct Retained<'a> {
    pub identity: Identity<'a>,
    pub status: &'a str,
    pub paths: &'a [&'a str],
    pub truncated: bool,
    pub head: &'a str,
    pub heads: &'a [&'a str],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PairKey<'a> {
    pub repo_seal: &'a str,
    pub path: &'a str,
    pub parent: &'a str,
    pub head: &'a str,
    pub base_blob: Option<&'a str>,
    pub child_blob: &'a str,
}

#[derive(Clone, Copy)]
pub(crate) struct Blob<'a> {
    pub mode: &'a str,
    pub sha256: &'a str,
    pub bytes: &'a [u8],
}

#[derive(Clone, Copy)]
pub(crate) struct Stat<'a> {
    // Captured from the same fixed range/name and oid pair, not caller estimates.
    pub pair: PairKey<'a>,
    pub status: &'a str,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct Captured<'a> {
    pub pair: PairKey<'a>,
    pub head_parents: &'a [&'a str],
    pub base: Option<Blob<'a>>,
    pub child: Blob<'a>,
    pub stat: Stat<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Withheld; // One opaque reason for both views, no path or bytes.
pub(crate) struct Views {
    pub index: Value,
    pub diff: Value,
}

fn fixed_hex(s: &str, width: usize) -> bool {
    s.len() == width
        && s.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
        && s.bytes().any(|c| c != b'0')
}

fn identity_ok(i: Identity<'_>) -> bool {
    let b64url = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    (1..=160).contains(&i.task.len())
        && i.task.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c,b'-'|b'_'))
        && (1..=128).contains(&i.workspace.len()) && i.workspace.trim() == i.workspace
        && !matches!(i.workspace,"."|"..")
        && i.workspace.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c,b' '|b'_'|b'-'|b'.'))
        && i.principal.len() == 43 && i.principal.bytes().all(|c| b64url.contains(&c))
        // Last two bits of the 43rd base64url character must be zero for 32B.
        && b64url.iter().step_by(4).any(|&c| c==i.principal.as_bytes()[42])
}

fn literal_path(s: &str) -> bool {
    // Deliberately narrower than the release. No rewriting, drive syntax,
    // magic, hidden directories, percent escapes, control or Unicode aliases.
    if s.len() > 240 || s.is_empty() || s.contains("//") {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    for p in lower.split('/') {
        if p.is_empty()
            || p.starts_with(['.', '-'])
            || p.ends_with('.')
            || p.trim() != p
            || !p
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_' | b'.' | b'-'))
            || matches!(
                p,
                "node_modules"
                    | "dist"
                    | "build"
                    | "target"
                    | "coverage"
                    | "vendor"
                    | "bin"
                    | "obj"
                    | "__pycache__"
                    | "venv"
                    | "secret"
                    | "secrets"
                    | "credential"
                    | "credentials"
            )
        {
            return false;
        }
    }
    let leaf = lower.rsplit('/').next().unwrap_or("");
    !matches!(leaf, "id_rsa" | "id_ed25519" | "kubeconfig")
        && !["secret.", "secrets.", "credential.", "credentials."]
            .iter()
            .any(|p| leaf.starts_with(p))
        && ![".key", ".pem", ".p12", ".pfx"]
            .iter()
            .any(|p| leaf.ends_with(p))
        && !(leaf.ends_with(".json")
            && (leaf.starts_with("service-account") || leaf.starts_with("firebase-adminsdk")))
        && !lower.contains("gcloud/credentials")
}

fn language(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    if name == "dockerfile" {
        return "dockerfile";
    }
    match name
        .rsplit_once('.')
        .map(|(_, suffix)| suffix)
        .unwrap_or("")
    {
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "json" => "json",
        "css" => "css",
        "scss" => "scss",
        "html" => "html",
        "md" => "markdown",
        "py" => "python",
        "go" => "go",
        "rs" => "rust",
        "java" => "java",
        "kt" => "kotlin",
        "cs" => "csharp",
        "cpp" | "h" => "cpp",
        "c" => "c",
        "sh" => "shell",
        "ps1" => "powershell",
        "sql" => "sql",
        "xml" => "xml",
        "yml" | "yaml" => "yaml",
        _ => "plaintext",
    }
}

fn read_blob<'a>(b: Blob<'a>, oid: &str) -> Result<&'a str, Withheld> {
    if b.mode != "100644"
        || b.bytes.len() > MAX_BYTES
        || !fixed_hex(oid, 40)
        || !fixed_hex(b.sha256, 64)
        || b.bytes.contains(&0)
    {
        return Err(Withheld);
    }
    let text = std::str::from_utf8(b.bytes).map_err(|_| Withheld)?;
    if format!("{:x}", Sha256::digest(b.bytes)) != b.sha256 {
        return Err(Withheld);
    }
    // Git SHA-1 here identifies a blob in an independently verified SHA-1
    // repository. It is not an authentication primitive or repository proof.
    let mut sha1 = Sha1::new();
    sha1.update(format!("blob {}\0", b.bytes.len()).as_bytes());
    sha1.update(b.bytes);
    if sha1.digest().to_string() != oid {
        return Err(Withheld);
    }
    Ok(text)
}

// Git's attested numstat is the source; do not manufacture counts. Require
// the supplied pair also to agree with a bounded independent minimum edit
// count over exact LF-inclusive lines. Nonminimal Git heuristics or an
// excessively complex interior withhold instead of lying about Git stats.
fn stats_consistent<'a>(base: &'a str, child: &'a str, stat: Stat<'_>) -> bool {
    let nlines = |s: &str| {
        s.as_bytes().iter().filter(|&&b| b == b'\n').count()
            + usize::from(!s.is_empty() && !s.ends_with('\n'))
    };
    let n = nlines(base);
    let m = nlines(child);
    let Ok(add) = usize::try_from(stat.additions) else {
        return false;
    };
    let Ok(del) = usize::try_from(stat.deletions) else {
        return false;
    };
    if add > m || del > n || add + del == 0 || n - del != m - add {
        return false;
    }
    // Trim entire matching lines without allocation. Equal lines from each
    // end can always participate in an LCS. Preserve CR, spaces and final LF.
    let prefix = base
        .split_inclusive('\n')
        .zip(child.split_inclusive('\n'))
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum::<usize>();
    let (a, b) = (&base[prefix..], &child[prefix..]);
    let suffix = a
        .split_inclusive('\n')
        .rev()
        .zip(b.split_inclusive('\n').rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum::<usize>();
    let (a, b) = (&a[..a.len() - suffix], &b[..b.len() - suffix]);
    let (al, bl) = (nlines(a), nlines(b));
    if add > bl || del > al {
        return false;
    }
    if al == 0 || bl == 0 {
        return (del, add) == (al, bl);
    }
    if al > 4096 || bl > 4096 || al * bl > 262144 {
        return false;
    }
    // Intern exact line slices once. Dynamic programming then compares ids,
    // not strings (e.g. giant lines with long common prefixes).
    let mut dict = std::collections::BTreeMap::<&str, usize>::new();
    let mut ids = |lines: Vec<&'a str>| -> Vec<usize> {
        lines
            .into_iter()
            .map(|line| {
                let next = dict.len();
                *dict.entry(line).or_insert(next)
            })
            .collect()
    };
    let (ai, bi) = (
        ids(a.split_inclusive('\n').collect()),
        ids(b.split_inclusive('\n').collect()),
    );
    let mut lcs = vec![0usize; bi.len() + 1];
    for x in ai {
        let mut prev = 0;
        for (j, &y) in bi.iter().enumerate() {
            let old = lcs[j + 1];
            lcs[j + 1] = if x == y { prev + 1 } else { old.max(lcs[j]) };
            prev = old;
        }
    }
    let common = lcs[bi.len()];
    (del, add) == (al - common, bl - common)
}

pub(crate) fn project(
    s: Selection<'_>,
    row: Retained<'_>,
    g: Captured<'_>,
) -> Result<Views, Withheld> {
    let p = g.pair;
    if !identity_ok(s.identity)
        || s.identity != row.identity
        || !literal_path(s.path)
        || !fixed_hex(s.repo_seal, 64)
        || !fixed_hex(s.parent, 40)
        || !fixed_hex(s.head, 40)
        || s.parent == s.head
        || !matches!(row.status, "completed" | "cancelled" | "failed")
        || row.truncated
        || row.paths != [s.path]
        || row.head != s.head
        || row.heads != [s.head]
        || p.repo_seal != s.repo_seal
        || p.path != s.path
        || p.parent != s.parent
        || p.head != s.head
        || g.head_parents != [s.parent]
        || p.base_blob == Some(p.child_blob)
        || g.stat.pair != p
    {
        return Err(Withheld);
    }
    let (base, base_exists, code, label, tone) = match (g.base, p.base_blob, g.stat.status) {
        (Some(blob), Some(oid), "M") => (read_blob(blob, oid)?, true, "M", "Modified", "warning"),
        (None, None, "A") => ("", false, "A", "Added", "success"),
        _ => return Err(Withheld),
    };
    let current = read_blob(g.child, p.child_blob)?;
    if base == current || !stats_consistent(base, current, g.stat) {
        return Err(Withheld);
    }
    let task = s.identity.task;
    let ws = s.identity.workspace;
    let path = s.path;
    let head = s.head;
    let index = json!({"ok":true,"work_id":task,"workspace":ws,
        "workspaceMode":"visible","integrationStatus":"not_applicable","status":row.status,
        "readOnly":true,"writable":false,"files":[path],"changedFiles":[path],
        "changedFileStatuses":{(path):{"code":code,"label":label,"tone":tone,
            "additions":g.stat.additions,"deletions":g.stat.deletions,"historyMode":"committed"}},
        "changedFileCount":1,"fileCount":1,"historyMode":"committed","historyAvailable":true,
        "commitHead":head,"commitHeads":[head],"commitSource":"recorded","truncated":false});
    let diff = json!({"ok":true,"work_id":task,"workspace":ws,"path":path,"content":current,
        "sha256":g.child.sha256,"exists":true,"baseContent":base,"baseExists":base_exists,
        "baseAvailable":true,"language":language(path),"writable":false,"readOnly":true,
        "historyMode":"committed","commitHead":head,"commitHeads":[head],"commitSource":"recorded"});
    Ok(Views { index, diff })
}
