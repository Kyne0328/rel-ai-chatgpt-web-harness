//! Pure local 1.3.0 exact-leaf working-tree review projection.
//!
//! Authority, policy, same-scope reads and rechecks are the caller's job.
//! This module neither opens files nor invokes Git, reads task or journal
//! state, accepts wire proofs, or upgrades a file/edit grant to review.
#![cfg(target_os = "linux")]

use serde_json::{Value, json};
use sha1_smol::Sha1;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt::Write as _;

const MAX_TEXT: usize = 64 * 1024;
const MAX_LINES: usize = 256;
const MAX_REPLACED_LINES: usize = 16;
const CONTEXT: usize = 3;
const MAX_PUBLIC_PATCH: usize = 64 * 1024;
#[cfg(test)]
pub(crate) const DEFAULT_MAX_BYTES: usize = 1024 * 1024;
pub(crate) const RELEASE_MAX_BYTES: usize = 5 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DiffWithheld;

impl DiffWithheld {
    pub(crate) fn payload(self) -> Value {
        json!({"ok":false, "error":"The exact selected file review is unavailable."})
    }
}

type Result<T> = std::result::Result<T, DiffWithheld>;

fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(DiffWithheld) }
}

/// These are actual Git index-header tokens established by the held local
/// object-name/config policy, not hints from MCP or an assertion that
/// Git always abbreviates to seven. The product rechecks both against
/// independently recomputed full binary object identities.
#[derive(Clone, Copy)]
pub(crate) struct ObjectPrefixes<'a> {
    baseline: &'a str,
    current: &'a str,
}

impl<'a> ObjectPrefixes<'a> {
    pub(crate) fn from_verified_policy(baseline: &'a str, current: &'a str) -> Self {
        Self { baseline, current }
    }
}

/// Only the independent local exact-leaf review custodian constructs this.
/// It has already established ordinary 100644 index-v2 and current leaf
/// modes; selected local non-unborn HEAD/ref/tree identity (no upstream) and
/// its exact 100644 slot; same held owner, root and approved path policy;
/// stable bounded reads of the actual named current file and exact local
/// index blob; and consent to disclose their bounded patch context. None of
/// these data types implement deserialization; neither edit approval nor
/// raw provenance strings sent by a client can stand in for the custodian.
///
/// Use only a supported SHA-1 loose layout with no attribute/filter/textconv
/// or external driver semantics. Return the result only once all paired
/// file, index, object, ref and policy rechecks are still true.
pub(crate) struct VerifiedCapture<'a> {
    workspace: &'a str,
    leaf: &'a str,
    branch: &'a str,
    baseline: &'a [u8],
    current: &'a [u8],
    baseline_sha256: [u8; 32],
    current_sha256: [u8; 32],
    index_blob_sha1: [u8; 20],
    head_blob_sha1: [u8; 20],
    prefixes: Option<ObjectPrefixes<'a>>,
}

impl<'a> VerifiedCapture<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_verified_custody(
        workspace: &'a str,
        leaf: &'a str,
        branch: &'a str,
        baseline: &'a [u8],
        current: &'a [u8],
        baseline_sha256: [u8; 32],
        current_sha256: [u8; 32],
        index_blob_sha1: [u8; 20],
        head_blob_sha1: [u8; 20],
        prefixes: Option<ObjectPrefixes<'a>>,
    ) -> Self {
        Self {
            workspace,
            leaf,
            branch,
            baseline,
            current,
            baseline_sha256,
            current_sha256,
            index_blob_sha1,
            head_blob_sha1,
            prefixes,
        }
    }
}

fn ascii_name(name: &str, cap: usize) -> bool {
    (1..=cap).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn leaf_ok(leaf: &str) -> bool {
    // No pathspec/quoting or path rewrite. This extra guard cannot replace the
    // exact managed owner's stock protected-path and both-version approval.
    let Some((stem, suffix)) = leaf.rsplit_once('.') else {
        return false;
    };
    if !ascii_name(stem, 62)
        || !matches!(suffix, "md" | "txt")
        || !crate::released_read::ordinary(leaf)
    {
        return false;
    }
    !matches!(
        stem.to_ascii_lowercase().as_str(),
        "secret"
            | "secrets"
            | "credential"
            | "credentials"
            | "password"
            | "passwords"
            | "token"
            | "tokens"
            | "con"
            | "prn"
            | "aux"
            | "nul"
    )
}

fn body(bytes: &[u8]) -> Result<&str> {
    require(bytes.len() <= MAX_TEXT)?;
    let text = std::str::from_utf8(bytes).map_err(|_| DiffWithheld)?;
    // This tranche deliberately excludes unstabilized EOL, nonterminated,
    // binary and control/format text. Do not normalize any admitted line.
    require(text.is_empty() || text.ends_with('\n'))?;
    require(!text.chars().any(|c| {
        (c.is_control() && !matches!(c, '\t' | '\n'))
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    }))?;
    require(text.split_inclusive('\n').take(MAX_LINES + 1).count() <= MAX_LINES)?;
    Ok(text)
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn git_blob(bytes: &[u8]) -> [u8; 20] {
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", bytes.len()).as_bytes());
    hash.update(bytes);
    hash.digest().bytes()
}

fn is_oid_prefix(s: &str, id: [u8; 20]) -> bool {
    if !(7..=40).contains(&s.len()) {
        return false;
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    s.bytes().enumerate().all(|(i, b)| {
        let slot = id[i / 2];
        let actual = if i % 2 == 0 { slot >> 4 } else { slot & 15 };
        b == HEX[usize::from(actual)]
    })
}

fn js_space(c: char) -> bool {
    matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}'
        | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}'
        | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn render(
    leaf: &str,
    baseline: &str,
    current: &str,
    prefixes: ObjectPrefixes<'_>,
    byte_limit: usize,
) -> Result<String> {
    let old: Vec<_> = baseline.split_inclusive('\n').collect();
    let new: Vec<_> = current.split_inclusive('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old_end = old.len() - suffix;
    let new_end = new.len() - suffix;
    let removed = &old[prefix..old_end];
    let inserted = &new[prefix..new_end];
    require(
        (1..=MAX_REPLACED_LINES).contains(&removed.len())
            && (1..=MAX_REPLACED_LINES).contains(&inserted.len()),
    )?;

    // Every common occurrence must belong to these fixed prefix/suffix
    // anchors. Repeated unchanged lines are safe: their ordinal match still
    // consumes every occurrence. A changed occurrence that also appears
    // anywhere on the opposite side can change alignment/i.e. hunk placement.
    let old_set: BTreeSet<_> = old.iter().copied().collect();
    let new_set: BTreeSet<_> = new.iter().copied().collect();
    require(
        !removed.iter().any(|line| new_set.contains(*line))
            && !inserted.iter().any(|line| old_set.contains(*line)),
    )?;
    let context_start = prefix.saturating_sub(CONTEXT);
    let tail = CONTEXT.min(suffix);
    // No filename-driver function context in the admitted checkout. A
    // leading hunk cannot have an earlier function heading. A delayed hunk
    // is initially supported only if all earlier lines are blank ASCII
    // (where default heading search cannot find a label). Other genuine
    // replacements are withheld, not rendered with a guessed @@ heading.
    require(
        old[..context_start]
            .iter()
            .all(|line| line.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n'))),
    )?;
    let start = context_start + 1;
    fn range(out: &mut String, start: usize, len: usize) {
        let _ = if len == 1 {
            write!(out, "{start}")
        } else {
            write!(out, "{start},{len}")
        };
    }
    let mut patch = String::with_capacity(256);
    let _ = write!(
        patch,
        "diff --git a/{leaf} b/{leaf}\nindex {}..{} 100644\n--- a/{leaf}\n+++ b/{leaf}\n@@ -",
        prefixes.baseline, prefixes.current
    );
    range(&mut patch, start, old_end - context_start + tail);
    patch.push_str(" +");
    range(&mut patch, start, new_end - context_start + tail);
    patch.push_str(" @@\n");
    for (sign, group) in [
        (' ', &old[context_start..prefix]),
        ('-', removed),
        ('+', inserted),
        (' ', &old[old_end..old_end + tail]),
    ] {
        for line in group {
            // Limit the actual raw bytes prior to stock String.trim(). A
            // tagged oversized Git buffer returns a different tail marker;
            // this bounded full-patch lane never invents it.
            require(patch.len() + 1 + line.len() <= byte_limit)?;
            patch.push(sign);
            patch.push_str(line);
        }
    }
    Ok(patch.trim_matches(js_space).to_owned())
}

/// Produce the full local stdio result, never the distinct HTTP connector's
/// reduced reply. `max_bytes` is already schema-admitted (ordinary reviewed
/// path, `staged:false`, `scope:'workspace'`, no task).
pub(crate) fn project(capture: VerifiedCapture<'_>, max_bytes: usize) -> Result<Value> {
    require(
        (1000..=RELEASE_MAX_BYTES).contains(&max_bytes)
            && ascii_name(capture.workspace, 64)
            && leaf_ok(capture.leaf)
            && ascii_name(capture.branch, 64)
            && capture.branch != "HEAD",
    )?;
    let baseline = body(capture.baseline)?;
    let current = body(capture.current)?;
    let actual_base = git_blob(capture.baseline);
    let actual_now = git_blob(capture.current);
    require(
        digest(capture.baseline) == capture.baseline_sha256
            && digest(capture.current) == capture.current_sha256
            && actual_base == capture.index_blob_sha1
            && actual_base == capture.head_blob_sha1,
    )?;
    let changed = baseline != current;
    let branch = capture.branch;
    let leaf = capture.leaf;
    let (diff, reviewed, entries, status) = if changed {
        let prefixes = capture.prefixes.ok_or(DiffWithheld)?;
        require(
            actual_base != actual_now
                && prefixes.baseline != prefixes.current
                && is_oid_prefix(prefixes.baseline, actual_base)
                && is_oid_prefix(prefixes.current, actual_now),
        )?;
        let diff = render(
            leaf,
            baseline,
            current,
            prefixes,
            max_bytes.min(MAX_PUBLIC_PATCH),
        )?;
        let raw = format!(" M {leaf}");
        let entries = json!([{"path":leaf,"indexStatus":" ","worktreeStatus":"M","untracked":false,
            "raw":raw,"owner":"unknown"}]);
        (diff, vec![leaf], entries, format!("## {branch}\n{raw}\n"))
    } else {
        (
            String::new(),
            Vec::new(),
            json!([]),
            format!("## {branch}\n"),
        )
    };
    Ok(exact_dto(
        capture.workspace,
        leaf,
        branch,
        false,
        diff,
        reviewed,
        entries,
        status,
    ))
}

/// Separate owner-approved HEAD and index bodies. The custodian must also
/// establish that the selected working file still equals the index; this
/// deliberately does not model a file with simultaneous working edits.
pub(crate) struct VerifiedStagedCapture<'a> {
    workspace: &'a str,
    leaf: &'a str,
    branch: &'a str,
    head: &'a [u8],
    indexed: &'a [u8],
    head_sha256: [u8; 32],
    indexed_sha256: [u8; 32],
    head_sha1: [u8; 20],
    index_sha1: [u8; 20],
    prefixes: ObjectPrefixes<'a>,
}

impl<'a> VerifiedStagedCapture<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_verified_custody(
        workspace: &'a str,
        leaf: &'a str,
        branch: &'a str,
        head: &'a [u8],
        indexed: &'a [u8],
        head_sha256: [u8; 32],
        indexed_sha256: [u8; 32],
        head_sha1: [u8; 20],
        index_sha1: [u8; 20],
        prefixes: ObjectPrefixes<'a>,
    ) -> Self {
        Self {
            workspace,
            leaf,
            branch,
            head,
            indexed,
            head_sha256,
            indexed_sha256,
            head_sha1,
            index_sha1,
            prefixes,
        }
    }
}

/// Read-only stock-compatible stdout projection for the selected staged file.
/// No reply may escape until the caller proves post-projection custody again.
pub(crate) fn project_staged(c: VerifiedStagedCapture<'_>, max_bytes: usize) -> Result<Value> {
    require(
        (1000..=RELEASE_MAX_BYTES).contains(&max_bytes)
            && ascii_name(c.workspace, 64)
            && leaf_ok(c.leaf)
            && ascii_name(c.branch, 64)
            && c.branch != "HEAD",
    )?;
    let head = body(c.head)?;
    let indexed = body(c.indexed)?;
    require(
        head != indexed
            && c.head_sha1 != c.index_sha1
            && digest(c.head) == c.head_sha256
            && digest(c.indexed) == c.indexed_sha256
            && git_blob(c.head) == c.head_sha1
            && git_blob(c.indexed) == c.index_sha1
            && c.prefixes.baseline != c.prefixes.current
            && is_oid_prefix(c.prefixes.baseline, c.head_sha1)
            && is_oid_prefix(c.prefixes.current, c.index_sha1),
    )?;
    let diff = render(
        c.leaf,
        head,
        indexed,
        c.prefixes,
        max_bytes.min(MAX_PUBLIC_PATCH),
    )?;
    let raw = format!("M  {}", c.leaf);
    let status = format!("## {}\n{raw}\n", c.branch);
    let entries = json!([{"path":c.leaf,"indexStatus":"M","worktreeStatus":" ","untracked":false,
         "raw":raw,"owner":"unknown"}]);
    Ok(exact_dto(
        c.workspace,
        c.leaf,
        c.branch,
        true,
        diff,
        vec![c.leaf],
        entries,
        status,
    ))
}

#[allow(clippy::too_many_arguments)]
fn exact_dto(
    workspace: &str,
    leaf: &str,
    branch: &str,
    staged: bool,
    diff: String,
    reviewed: Vec<&str>,
    entries: Value,
    status: String,
) -> Value {
    let mut digest = Sha256::new();
    digest.update(diff.as_bytes());
    digest.update(b"[]");
    // In stock explicit path + workspace (no Work), `inventory` equals the
    // single eligible exact-path observation, not a repository-wide scan.
    // Its empty excluded list says nothing about siblings or global status.
    json!({
        "ok":true,"workspace":workspace,"path":leaf,"staged":staged,"redactSensitive":false,
        "reviewScope":"workspace","reviewedScope":"workspace","reviewHash":format!("{:x}",digest.finalize()),
        "reviewedFiles":reviewed,"excludedWorkspaceFilesComplete":true,"excludedWorkspaceFiles":[],
        "status":status,"branch":branch,"aheadBehind":null,"statusEntries":entries,
        "sessionChangedFiles":[],"baselineChangedFiles":[],"untrackedSessionFiles":[],
        "untrackedBaselineFiles":[],"diff":diff,"diffTruncated":false,"untrackedReadOmitted":false,
        "sensitiveReview":[],"sensitiveValuesReturned":false,"exitCode":0
    })
}

#[cfg(test)]
#[path = "released_owned_exact_diff_tests.rs"]
mod tests;
