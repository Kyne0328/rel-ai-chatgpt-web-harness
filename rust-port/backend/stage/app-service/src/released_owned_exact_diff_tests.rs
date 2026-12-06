use super::*;
use std::fmt::Write as _;

const ORIGINAL: &[u8] =
    "Review checklist\nreview-state = pending\nShared marker\nShared marker\nKeep this café line.\n"
        .as_bytes();
const MODIFIED: &[u8] =
    "Review checklist\nreview-state = reviewed\nShared marker\nShared marker\nKeep this café line.\n"
        .as_bytes();
const EXPECTED: &str = concat!(
    "diff --git a/checklist.txt b/checklist.txt\n",
    "index 58516f1..8c2655f 100644\n",
    "--- a/checklist.txt\n",
    "+++ b/checklist.txt\n",
    "@@ -1,5 +1,5 @@\n",
    " Review checklist\n",
    "-review-state = pending\n",
    "+review-state = reviewed\n",
    " Shared marker\n",
    " Shared marker\n",
    " Keep this café line."
);

fn input<'a>(
    old: &'a [u8],
    new: &'a [u8],
    prefixes: Option<ObjectPrefixes<'a>>,
) -> VerifiedCapture<'a> {
    let base_oid = git_blob(old);
    VerifiedCapture::from_verified_custody(
        "demo",
        "checklist.txt",
        "main",
        old,
        new,
        digest(old),
        digest(new),
        base_oid,
        base_oid,
        prefixes,
    )
}

fn hex(oid: [u8; 20]) -> String {
    oid.iter().fold(String::new(), |mut s, byte| {
        let _ = write!(&mut s, "{byte:02x}");
        s
    })
}

#[test]
fn changed_p21_pair_keeps_repeated_unchanged_context_and_exact_wire_hash() {
    let p = ObjectPrefixes::from_verified_policy("58516f1", "8c2655f");
    let dto = project(input(ORIGINAL, MODIFIED, Some(p)), 1024).unwrap();
    assert_eq!(
        dto,
        json!({
            "ok":true,"workspace":"demo","path":"checklist.txt","staged":false,"redactSensitive":false,
            "reviewScope":"workspace","reviewedScope":"workspace",
            "reviewHash":"57bec0745686e5b175f0df214f18ee07fd0fcc2ccb808f4c64d99bbfe300d3ce",
            "reviewedFiles":["checklist.txt"],"excludedWorkspaceFilesComplete":true,
            "excludedWorkspaceFiles":[],"status":"## main\n M checklist.txt\n","branch":"main",
            "aheadBehind":null,"statusEntries":[{"path":"checklist.txt","indexStatus":" ",
                "worktreeStatus":"M","untracked":false,"raw":" M checklist.txt","owner":"unknown"}],
            "sessionChangedFiles":[],"baselineChangedFiles":[],"untrackedSessionFiles":[],
            "untrackedBaselineFiles":[],"diff":EXPECTED,"diffTruncated":false,
            "untrackedReadOmitted":false,"sensitiveReview":[],"sensitiveValuesReturned":false,"exitCode":0
        })
    );
}

#[test]
fn a_clean_selected_file_never_claims_global_clean_or_needs_prefixes() {
    for bytes in [ORIGINAL, b"" as &[u8]] {
        let mut cap = input(bytes, bytes, None);
        cap.branch = "branch-verified-by-caller";
        let clean = project(cap, 1024).unwrap();
        assert_eq!(clean["diff"], "");
        assert_eq!(
            clean["reviewHash"],
            "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945"
        );
        assert_eq!(clean["branch"], "branch-verified-by-caller");
        assert_eq!(clean["status"], "## branch-verified-by-caller\n");
        assert_eq!(clean["statusEntries"], json!([]));
        assert_eq!(clean["reviewedFiles"], json!([]));
        assert!(clean.get("clean").is_none());
        assert!(clean.get("work_id").is_none());
        assert!(clean.get("baselineSource").is_none());
    }
}

#[test]
fn foreign_labels_authority_proof_mismatch_and_unknown_prefixes_do_not_emit_diff() {
    for leaf in [
        "other/path.txt",
        ".env",
        "secret.txt",
        "tokens.txt",
        "a[b].txt",
        "-file.txt",
        "bad\\name.md",
        "escaped%2F.txt",
        "demo\n.txt",
        "a.b.txt",
    ] {
        let mut f = input(ORIGINAL, ORIGINAL, None);
        f.leaf = leaf;
        assert_eq!(project(f, DEFAULT_MAX_BYTES), Err(DiffWithheld), "{leaf}");
    }
    for branch in ["HEAD", "nested/branch", "upstream name", "main\n", ""] {
        let mut f = input(ORIGINAL, ORIGINAL, None);
        f.branch = branch;
        assert_eq!(
            project(f, DEFAULT_MAX_BYTES),
            Err(DiffWithheld),
            "{branch:?}"
        );
    }
    let mutators: [fn(&mut VerifiedCapture<'_>); 5] = [
        |f: &mut VerifiedCapture<'_>| f.index_blob_sha1[0] ^= 1,
        |f: &mut VerifiedCapture<'_>| f.head_blob_sha1[0] ^= 1,
        |f: &mut VerifiedCapture<'_>| f.current_sha256[0] ^= 1,
        |f: &mut VerifiedCapture<'_>| f.baseline_sha256[0] ^= 1,
        |f: &mut VerifiedCapture<'_>| f.workspace = "../demo",
    ];
    for mutate in mutators {
        let mut f = input(ORIGINAL, ORIGINAL, None);
        mutate(&mut f);
        assert_eq!(project(f, DEFAULT_MAX_BYTES), Err(DiffWithheld));
    }
    for policy in [
        None,
        Some(ObjectPrefixes::from_verified_policy("58516f1", "8c26550")),
        Some(ObjectPrefixes::from_verified_policy("58516f1", "58516f1")),
        Some(ObjectPrefixes::from_verified_policy("58516f", "8c2655f")),
        Some(ObjectPrefixes::from_verified_policy("58516F1", "8c2655f")),
    ] {
        assert_eq!(
            project(input(ORIGINAL, MODIFIED, policy), 1024),
            Err(DiffWithheld)
        );
    }
    assert_eq!(
        DiffWithheld.payload(),
        json!({"ok":false,"error":"The exact selected file review is unavailable."})
    );
}

fn shown(old: &[u8], new: &[u8], max: usize) -> Result<Value> {
    let a = hex(git_blob(old));
    let b = hex(git_blob(new));
    project(
        input(
            old,
            new,
            Some(ObjectPrefixes::from_verified_policy(&a[..7], &b[..7])),
        ),
        max,
    )
}

#[test]
fn one_hunk_proves_canonical_ranges_and_three_line_bounds() {
    let branch_free_a = b"\n\n\nA\nB\nC\nold\nnext1\nnext2\nnext3\nnot-disclosed\n";
    let branch_free_b = b"\n\n\nA\nB\nC\nnew-one\nnew-two\nnext1\nnext2\nnext3\nnot-disclosed\n";
    let response = shown(branch_free_a, branch_free_b, DEFAULT_MAX_BYTES).unwrap();
    let diff = response["diff"].as_str().unwrap();
    assert!(diff.ends_with(
        "@@ -4,7 +4,8 @@\n A\n B\n C\n-old\n+new-one\n+new-two\n next1\n next2\n next3"
    ));
    assert!(!diff.contains("not-disclosed"));
    let one = shown(b"old\n", b"new\n", DEFAULT_MAX_BYTES).unwrap();
    assert!(
        one["diff"]
            .as_str()
            .unwrap()
            .ends_with("@@ -1 +1 @@\n-old\n+new")
    );
}

#[test]
fn withhold_unknown_hunk_labels_alignment_non_text_and_minimum_or_raw_budget() {
    for (old, new) in [
        (
            &b"a\nold one\ncommon\nold two\nz\n"[..],
            &b"a\nnew one\ncommon\nnew two\nz\n"[..],
        ),
        (
            b"a\nrepeat\nold\nrepeat\nz\n",
            b"a\nrepeat\nnew\nnewer\nz\n",
        ),
        (b"heading\na\nb\nc\nold\n", b"heading\na\nb\nc\nnew\n"),
        (b"a\n", b"a\nnew\n"),
        (b"old\na\n", b"a\n"),
        (b"bad\r\n", b"ok\r\n"),
        (b"without final LF", b"other\n"),
        (b"bad\0\n", b"other\n"),
        (b"bad\xff\n", b"other\n"),
        ("hidden \u{202e}\n".as_bytes(), b"other\n"),
    ] {
        assert_eq!(shown(old, new, DEFAULT_MAX_BYTES), Err(DiffWithheld));
    }
    let large1 = format!("{}\n", "é".repeat(300));
    let large2 = format!("{}\n", "e".repeat(300));
    assert_eq!(
        shown(large1.as_bytes(), large2.as_bytes(), 1000),
        Err(DiffWithheld)
    );
    let too_many = format!("{}old\n", "\n".repeat(MAX_LINES));
    assert_eq!(
        shown(too_many.as_bytes(), b"new\n", DEFAULT_MAX_BYTES),
        Err(DiffWithheld)
    );
    assert_eq!(shown(ORIGINAL, MODIFIED, 999), Err(DiffWithheld));
    assert_eq!(
        shown(ORIGINAL, MODIFIED, RELEASE_MAX_BYTES + 1),
        Err(DiffWithheld)
    );
}

#[test]
fn staged_uses_head_then_index_and_emits_only_independently_approved_leaf() {
    let p = ObjectPrefixes::from_verified_policy("58516f1", "8c2655f");
    let new = || {
        VerifiedStagedCapture::from_verified_custody(
            "demo",
            "checklist.txt",
            "main",
            ORIGINAL,
            MODIFIED,
            digest(ORIGINAL),
            digest(MODIFIED),
            git_blob(ORIGINAL),
            git_blob(MODIFIED),
            p,
        )
    };
    let dto = project_staged(new(), 1024).unwrap();
    assert_eq!(dto["diff"], EXPECTED);
    assert_eq!(dto["staged"], true);
    assert_eq!(dto["status"], "## main\nM  checklist.txt\n");
    assert_eq!(
        dto["statusEntries"],
        json!([{"path":"checklist.txt","indexStatus":"M",
        "worktreeStatus":" ","untracked":false,"raw":"M  checklist.txt","owner":"unknown"}])
    );
    assert_eq!(
        dto["reviewHash"],
        "57bec0745686e5b175f0df214f18ee07fd0fcc2ccb808f4c64d99bbfe300d3ce"
    );
    assert_eq!(dto["reviewedFiles"], json!(["checklist.txt"]));
    let mut cap = new();
    cap.head_sha1[0] ^= 1;
    assert_eq!(project_staged(cap, 1024), Err(DiffWithheld));
    let mut cap = new();
    cap.indexed_sha256[0] ^= 1;
    assert_eq!(project_staged(cap, 1024), Err(DiffWithheld));
    let mut cap = new();
    cap.indexed = ORIGINAL;
    assert_eq!(project_staged(cap, 1024), Err(DiffWithheld));
    let mut cap = new();
    cap.prefixes = ObjectPrefixes::from_verified_policy("8c2655f", "58516f1");
    assert_eq!(project_staged(cap, 1024), Err(DiffWithheld));
}
