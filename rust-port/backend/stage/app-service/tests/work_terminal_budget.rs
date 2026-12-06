//! The product HTTP router with actual Work and file grants but no listening socket.
#![cfg(target_os = "linux")]
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use relai_rust::{
    http,
    released_work_session::{LoopbackWork, OwnedWorkCopy},
    repo_read::ReadGrant,
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tower::ServiceExt;

const VERSION: &str = "2026-07-28";
const WORK: &str = "owned-work-disposable-fixture-bearer-only";
const META: &str = "owned-mcp-disposable-fixture-bearer-only";
const OUTSIDE: &str = "outside-disposable-fixture-bearer-only";
fn stamp(p: &Path) -> (Vec<u8>, i64, i64) {
    let m = fs::metadata(p).unwrap();
    (fs::read(p).unwrap(), m.mtime(), m.mtime_nsec())
}
async fn call(router: &Router, bearer: &str, args: Value) -> (StatusCode, Value) {
    let request = Request::builder().method("POST").uri("/mcp")
      .header("host","127.0.0.1:32150").header("content-type","application/json")
      .header("authorization",format!("Bearer {bearer}"))
      .header("mcp-protocol-version",VERSION).header("mcp-method","tools/call").header("mcp-name","relai_work")
      .body(Body::from(serde_json::to_vec(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
         "name":"relai_work","arguments":args,"_meta":{
           "io.modelcontextprotocol/protocolVersion":VERSION,"io.modelcontextprotocol/clientCapabilities":{}
         }}})).unwrap())).unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}
#[tokio::test]
#[ignore = "uses disposable exact closed release source produced by the lane oracle"]
async fn linked_product_router_keeps_work_authority_and_state() {
    let root = PathBuf::from(std::env::var_os("RELAI_EXACT_TERMINAL_BUDGET_FIXTURE").unwrap());
    let source = root.join("source/durable-state.sqlite");
    let dest = root.join("http-copy");
    let db = dest.join("durable-state.sqlite");
    let source_before = stamp(&source);
    fs::create_dir(root.join("file-scope")).unwrap();
    fs::write(
        root.join("file-scope/read.txt"),
        "file permission is not Work permission",
    )
    .unwrap();
    let config = json!({"workspaces":{"fixture-files":{"path":root.join("file-scope")}}});
    let grant = ReadGrant::new(&config, "fixture-files", vec!["read.txt".into()]).unwrap();
    let copy = OwnedWorkCopy::create_from_closed(&source, &dest).unwrap();
    let work = LoopbackWork::attach(&copy, WORK, Some(META), Some(META)).unwrap();
    let (router, _) =
        http::release_router(config, META.into(), 32150, Some(grant), Some(work), None).unwrap();
    let (code,body)=call(&router,WORK,json!({"action":"begin","title":"Inert closed local task","steps":[{"title":"Read the fixture","status":"completed"}]})).await;
    assert_eq!(code, StatusCode::OK);
    let work_id = body["result"]["structuredContent"]["work_id"]
        .as_str()
        .unwrap();
    // One existing admitted waiting status read receives the same byte receipt
    // without exposing new fields or writing the synthetic state.
    let before_open = stamp(&db);
    let (status, open) = call(
        &router, WORK,
        json!({"action":"status","work_id":work_id,"detail":"compact","maxResponseBytes":8192})
    ).await;
    assert_eq!(status, StatusCode::OK);
    let result = &open["result"];
    let open = &result["structuredContent"];
    assert_eq!(open["task"]["status"], "planning");
    assert_eq!(open["responseBudget"]["complete"], true);
    assert_eq!(open["responseBudget"]["returnedBytes"], serde_json::to_vec(result).unwrap().len());
    assert_eq!(stamp(&db), before_open);
    let (_, body) = call(
        &router,
        WORK,
        json!({"action":"complete","work_id":work_id,"summary":"The fixture was reviewed."}),
    )
    .await;
    assert_eq!(body["result"]["isError"], false);
    let kept = stamp(&db);
    let args =
        json!({"action":"status","work_id":work_id,"detail":"compact","maxResponseBytes":8192});
    let (status, body) = call(&router, WORK, args.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let result = &body["result"];
    let out = &result["structuredContent"];
    assert_eq!(out["task"]["summary"], "The fixture was reviewed.");
    assert_eq!(
        out["responseBudget"]["returnedBytes"],
        serde_json::to_vec(result).unwrap().len()
    );
    assert_eq!(out["responseBudget"]["complete"], true);
    for (bearer, code) in [(OUTSIDE, StatusCode::UNAUTHORIZED), (META, StatusCode::OK)] {
        let (status, other) = call(&router, bearer, args.clone()).await;
        assert_eq!(status, code);
        assert!(other.get("error").is_some(), "{other}");
        assert!(!other.to_string().contains(work_id));
    }
    let mut wrong = args.clone();
    wrong["work_id"] = json!("a-sibling-task");
    let (_, body) = call(&router, WORK, wrong).await;
    assert_eq!(
        body["result"]["structuredContent"]["errorCode"],
        "TASK_NOT_FOUND"
    );
    let mut wrong = args;
    wrong["workspace"] = json!("fixture-files");
    let (_, body) = call(&router, WORK, wrong).await;
    assert_eq!(
        body["result"]["structuredContent"]["errorCode"],
        "INVALID_TASK_INPUT"
    );
    assert_eq!(stamp(&db), kept);
    assert_eq!(stamp(&source), source_before);
}
