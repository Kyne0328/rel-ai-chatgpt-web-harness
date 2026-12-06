use super::*;

const PATH: &str = "docs/guide.md";
const OP: &str = "op_m123_010203a4b5c6";
const BODY: &[u8] = "before 😀\nreview old\n".as_bytes();

fn owner<'a>(path: &'a str, body: &[u8], old: &str, new: &str) -> TrustedOneLeaf<'a> {
    TrustedOneLeaf {
        workspace: "demo",
        path,
        expected_sha256: sha(body),
        approved_old_text_sha256: sha(old.as_bytes()),
        approved_new_text_sha256: sha(new.as_bytes()),
        allow_apply: true,
    }
}

fn request(owner: &TrustedOneLeaf<'_>, old: &str, new: &str, preview: bool) -> Value {
    json!({"workspace":owner.workspace,"path":owner.path,"expectedSha256":hex(owner.expected_sha256),
           "oldText":old,"newText":new,"occurrence":1,"dryRun":preview})
}

fn leaf(body: &[u8]) -> ObservedLeaf<'_> {
    ObservedLeaf { bytes: body, mode: 0o100600, nlink: 1 }
}

#[test]
fn absent_owner_or_wrong_scope_and_payload_are_constant_refusals() {
    let own = owner(PATH, BODY, "old", "new");
    let args = request(&own, "old", "new", true);
    assert!(tool(None).is_none());
    assert!(admit(&args, None).is_err());
    assert_eq!(EditUnavailable.payload(), json!({
        "ok":false,"mutationEffect":"none","changedFiles":[],"error":"Exact edit unavailable."
    }));
    for (key, value) in [
        ("workspace",json!("sibling")),("path",json!("docs/other.md")),
        ("expectedSha256",json!("0".repeat(64))),("oldText",json!("review")),
        ("newText",json!("other bytes")),("occurrence",json!(2)),
        ("dryRun",json!("yes")),("returnDiff",json!(true)),
        ("runChecks",json!(false)),("work_id",json!("existing-id")),
        ("semantic",json!({"action":"rename"})),("content",json!("whole")),
        ("stage",json!("start")),("edits",json!([])),("approval",json!(true)),
        ("root",json!("/other")),("replacements",json!([])),("level",json!("quick")),
    ] {
        let mut modified = args.clone();
        modified[key] = value;
        assert!(admit(&modified, Some(&own)).is_err(), "accepted {key}");
    }
    for path in [".env","docs/.git/config","credentials/guide.md","foo/secret.md",
        "docs/.private/guide.md","../guide.md","/tmp/guide.md","docs/*/guide.md"] {
        let prohibited = owner(path,BODY,"old","new");
        let args = request(&prohibited,"old","new",true);
        assert!(tool(Some(&prohibited)).is_none());
        assert!(admit(&args,Some(&prohibited)).is_err(),"accepted {path}");
    }
}

#[test]
fn checked_view_matches_stock_safe_subset_with_exact_utf8_byte_counts() {
    let own = owner(PATH, BODY, "😀", "φà!");
    let mut args = request(&own, "😀", "φà!", true);
    args["occurrence"] = json!(1.0);
    let typed = admit(&args, Some(&own)).unwrap();
    assert_eq!(typed.workspace(),"demo");
    assert_eq!(typed.path(),PATH);
    assert_eq!(typed.expected_sha256(),sha(BODY));
    assert_eq!(typed.phase(),Phase::Preview);
    assert_eq!(typed.old_text(),"😀");
    assert_eq!(typed.new_text(),"φà!");
    let plan = typed.prepare(leaf(BODY)).unwrap();
    assert!(plan.changed());
    let after = "before φà!\nreview old\n";
    assert_eq!(plan.after_sha256(),sha(after.as_bytes()));
    assert_eq!(plan.after_bytes(),after.len());
    assert_eq!(plan.preview(OP).unwrap(), json!({
        "ok":true,"workspace":"demo","path":PATH,"dryRun":true,
        "operationId":OP,"operation":"exactReplace","plannerPath":"replace",
        "plannerReason":PLANNER_REASON,
        "oldSha256":hex(sha(BODY)),"newSha256":hex(sha(after.as_bytes())),
        "changed":true,"changedFiles":[],"mutationEffect":"none",
        "replacements":[{"index":1,"matchesBefore":1,"occurrence":1,"oldBytes":4,"newBytes":5,"changed":true}]
    }));
    assert!(plan.preview("caller-supplied").is_err());
    assert_eq!(plan.apply_effect(FileOutcome::UnknownAfterAttempt),EditUnavailable.payload());
}

#[test]
fn positive_preview_neither_unlocks_an_apply_nor_selects_an_ambiguous_match() {
    let mut scoped = owner(PATH,BODY,"old","new");
    scoped.allow_apply = false;
    let args = request(&scoped,"old","new",true);
    assert!(admit(&args,Some(&scoped)).unwrap().prepare(leaf(BODY)).unwrap().preview(OP).is_ok());
    let mut args = request(&scoped,"old","new",false);
    assert!(admit(&args,Some(&scoped)).is_err());
    args.as_object_mut().unwrap().remove("dryRun");
    assert!(admit(&args,Some(&scoped)).is_err());
    for body in [b"old old".as_slice(), b"oldold".as_slice(), b"no match".as_slice()] {
        let scope = owner(PATH,body,"old","new");
        let args = request(&scope,"old","new",true);
        let typed = admit(&args,Some(&scope)).unwrap();
        assert!(typed.prepare(leaf(body)).is_err());
    }
    let overlap = owner(PATH,b"aaaaa","aaa","new");
    let args = request(&overlap,"aaa","new",true);
    assert!(admit(&args,Some(&overlap)).unwrap().prepare(leaf(b"aaaaa")).is_err());
}

#[test]
fn binary_executable_oversize_stale_unstable_and_special_leaf_are_withheld() {
    let scope = owner(PATH,BODY,"old","new");
    let args = request(&scope,"old","new",true);
    for (bytes,mode,nlink) in [
        (BODY,0o100700,1),(BODY,0o104600,1),(BODY,0o040600,1),
        (BODY,0o120600,1),(BODY,0o010600,1),(BODY,0o100600,2),
        (b"new bytes",0o100600,1),
    ] {
        assert!(admit(&args,Some(&scope)).unwrap().prepare(ObservedLeaf{bytes,mode,nlink}).is_err());
    }
    let huge = vec![b'x'; MAX_FILE_BYTES + 1];
    for bytes in [b"old\0".as_slice(),b"old\xff".as_slice(),huge.as_slice()] {
        let scope = owner(PATH,bytes,"old","new");
        let args = request(&scope,"old","new",true);
        assert!(admit(&args,Some(&scope)).unwrap().prepare(leaf(bytes)).is_err());
    }
}

#[test]
fn changed_file_only_noop_and_unknown_are_distinct_and_never_journaled_success() {
    let scope = owner(PATH,BODY,"old","");
    let mut args = request(&scope,"old","",false);
    args.as_object_mut().unwrap().remove("dryRun");
    let plan = admit(&args,Some(&scope)).unwrap().prepare(leaf(BODY)).unwrap();
    assert_eq!(plan.request().phase(),Phase::Apply);
    assert!(plan.preview(OP).is_err());
    let current_sha256 = plan.after_sha256();
    let current_bytes = plan.after_bytes();
    let effect = plan.apply_effect(FileOutcome::VerifiedFileOnly{current_sha256,current_bytes});
    assert_eq!(effect["ok"],false);
    assert_eq!(effect["mutationEffect"],"applied");
    assert_eq!(effect["verified"],true);
    assert_eq!(effect["changedFiles"],json!([PATH]));
    assert!(effect.get("operationId").is_none());
    assert!(effect["next"].as_str().unwrap().contains("Do not retry"));
    assert_eq!(plan.apply_effect(FileOutcome::RejectedBeforeAttempt),EditUnavailable.payload());
    let uncertain=plan.apply_effect(FileOutcome::UnknownAfterAttempt);
    assert_eq!(uncertain["mutationEffect"],"unknown");
    assert_eq!(uncertain["possibleChangedFiles"],json!([PATH]));
    assert!(uncertain.get("newSha256").is_none());
    assert_eq!(plan.apply_effect(FileOutcome::VerifiedFileOnly{
        current_sha256, current_bytes:current_bytes+1
    }),uncertain);

    let scope = owner(PATH,BODY,"old","old");
    let args = request(&scope,"old","old",false);
    let same = admit(&args,Some(&scope)).unwrap().prepare(leaf(BODY)).unwrap();
    let noop = same.apply_effect(FileOutcome::NoWrite{current_sha256:sha(BODY),current_bytes:BODY.len()});
    assert_eq!(noop["ok"],false);
    assert_eq!(noop["changed"],false);
    assert_eq!(noop["mutationEffect"],"none");
    assert!(noop.get("operationId").is_none());
    assert!(noop.get("verified").is_none());
}
