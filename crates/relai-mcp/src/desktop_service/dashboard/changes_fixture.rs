//! Authenticated end-to-end Changes fixture. All Git and Work state here
//! belongs to the test's disposable profile and newly configured project.
use super::*;
use std::process::Command;
pub(super) fn exercise(
    owner: &mut ServiceSupervisor,
    repo: &Path,
    state: &Path,
    project: &Path,
    port: u16,
) {
    let git = |args: &[&str]| {
        let output = Command::new("/usr/bin/git")
            .current_dir(project)
            .env_clear()
            .env("HOME", state)
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
    };
    git(&["init", "--initial-branch=main"]);
    fs::write(project.join("alpha.txt"), "baseline\n").unwrap();
    git(&["add", "alpha.txt"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=fixture@example.test",
        "commit",
        "-m",
        "fixture",
    ]);
    fs::write(project.join("ambient.txt"), "Not owned by the task.\n").unwrap();
    let mcp = |program: &str| {
        let result = Command::new(std::env::var_os("RELAI_TEST_NODE").unwrap())
            .env_clear().current_dir(repo).env("HOME",state)
            .args(["--input-type=module","-e"])
            .arg(format!(r#"import {{createHttpMcpSession}} from './test/helpers/http-mcp.mjs';
const client=await createHttpMcpSession("http://127.0.0.1:{port}",{{token:'dashboard-demo-test-token'}});
const call=async (name,args)=>{{
  const r=await client.request('tools/call',{{name,arguments:args}});
  const result=r.body.result?.structuredContent;
  if(!result?.ok) process.exit(1);
  return result;
}};
{program}"#))
            .output().unwrap();
        assert!(result.status.success());
        String::from_utf8(result.stdout).unwrap()
    };
    let id = mcp(
        r#"const work=await call('relai_work',{action:'begin',mode:'normal',bootstrap:'none',
        workspace:'beta',title:'Native Changes',objective:'Verify metadata.',
        steps:[{id:'test',title:'Check a change.',status:'pending'}]});
        process.stdout.write(work.work_id);"#,
    );
    assert!(crate::installed_action_protocol::uuid(&id));
    let request = |workspace: &str| {
        serde_json::from_value::<TaskChangesRequest>(
            json!({"id":id,"workspace":workspace,"cursor":null}),
        )
        .unwrap()
    };
    let view = |owner: &mut ServiceSupervisor| {
        serde_json::to_value(owner.task_changes(state, request("beta")).unwrap()).unwrap()
    };
    assert_eq!(view(owner)["files"], json!([]));
    mcp(&format!(
        r#"await call('relai_edit',{{workspace:'beta',work_id:'{id}',path:'alpha.txt',content:'fixture-content-private\n'}});"#
    ));
    let verified = view(owner);
    assert_eq!(
        verified["files"],
        json!([{"path":"alpha.txt","code":"M","historyMode":"live","additions":1,"deletions":1}])
    );
    assert!(!verified.to_string().contains("fixture-content-private"));
    let activity = serde_json::to_value(owner.recent_activity(state).unwrap()).unwrap();
    let rows = activity["entries"].as_array().unwrap();
    assert!(
        rows.iter().any(|row| row["tool"] == "edit"
            && row["status"] == "succeeded"
            && row["project"] == "beta"),
        "Expected a completed edit in the current project. Bounded classifications: {:?}",
        rows.iter()
            .map(|row| (&row["tool"], &row["status"], &row["project"]))
            .collect::<Vec<_>>()
    );
    for hidden in [
        "fixture-content-private",
        "alpha.txt",
        "ambient.txt",
        "Native Changes",
        "dashboard-demo-test-token",
        &id,
    ] {
        assert!(!activity.to_string().contains(hidden));
    }

    assert!(matches!(
        owner.task_changes(state, request("other")),
        Err(Conflict)
    ));
    mcp(&format!(
        "await call('relai_work',{{work_id:'{id}',action:'cancel'}});"
    ));
}
