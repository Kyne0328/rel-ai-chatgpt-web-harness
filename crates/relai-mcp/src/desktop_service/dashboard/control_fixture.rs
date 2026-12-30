//! Exercise native control against the supervised CLI, not a mocked endpoint.
//! Operate only on the disposable owner/profile created by the integration test.
use super::*;
use std::process::{Command, Stdio};

pub(super) fn exercise(
    owner: &mut ServiceSupervisor,
    repo: &Path,
    state: &Path,
    credentials: &Path,
    saved: &str,
    port: u16,
) {
    let run_mcp = |program: &str| {
        let mut cmd = Command::new(std::env::var_os("RELAI_TEST_NODE").unwrap());
        cmd.env_clear().current_dir(repo).env("HOME",state)
            .args(["--input-type=module", "-e"])
            .arg(format!(r#"import {{createHttpMcpSession}} from './test/helpers/http-mcp.mjs';
const client=await createHttpMcpSession("http://127.0.0.1:{port}",{{token:'dashboard-demo-test-token'}});
{program}"#));
        cmd
    };
    let created = run_mcp(r#"const start = await client.request("tools/call", {name:"relai_work",arguments:{
        action:"begin",mode:"normal",bootstrap:"none",workspace:"beta",title:"Native Work control",
        objective:"Exercise Stop and Cancel.",steps:[{id:"check",title:"Check the task.",status:"pending"}]}});
        const id = start.body.result.structuredContent.work_id;
        if(!id) process.exit(1);
        process.stdout.write(id);"#).output().unwrap();
    assert!(created.status.success());
    let id = String::from_utf8(created.stdout).unwrap();
    assert!(crate::installed_action_protocol::uuid(&id));
    let row = |owner: &mut ServiceSupervisor| {
        let page = serde_json::to_value(owner.task_history(state, None).unwrap()).unwrap();
        page["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap()
            .clone()
    };
    let start = row(owner);
    let request = |action: &str| -> TaskControl {
        serde_json::from_value(
            json!({"action":action,"id":id,"startedAt":start["startedAt"],"cursor":null}),
        )
        .unwrap()
    };
    let prepare = |owner: &mut ServiceSupervisor, action: &str| {
        owner.prepare_task_control(state, request(action))
    };
    let changed_credential = prepare(owner, "cancel").unwrap();
    fs::write(credentials, "REL_AI_MCP_TOKEN=not-the-service-token\n").unwrap();
    assert_eq!(
        owner.submit_task_control(state, changed_credential),
        Err(Unavailable)
    );
    fs::write(credentials, saved).unwrap();
    assert_eq!(row(owner)["status"], "planning");
    let mut running = run_mcp(
        r#"await client.request('tools/call',{name:'relai_exec',arguments:{
        workspace:'beta',work_id:process.argv[1],executable:'/usr/bin/sleep',argv:['12']}});"#,
    )
    .arg(&id)
    .stdout(Stdio::null())
    .spawn()
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if row(owner)["runningOperations"].as_u64().unwrap() > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "finite Work operation did not start"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let stop = prepare(owner, "stop").unwrap();
    let stale = prepare(owner, "stop").unwrap();
    assert!(stop.prompt().1.contains(&id));
    assert_eq!(
        owner.submit_task_control(state, stop),
        Ok(TaskControlResult::StopRequested { count: 1 })
    );
    assert!(running.wait().unwrap().success());
    let deadline = Instant::now() + Duration::from_secs(8);
    while row(owner)["runningOperations"].as_u64().unwrap() > 0 {
        assert!(Instant::now() < deadline, "stopped operation did not drain");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(owner.submit_task_control(state, stale), Err(Conflict));
    let cancel = prepare(owner, "cancel").unwrap();
    let stale = prepare(owner, "cancel").unwrap();
    assert_eq!(
        owner.submit_task_control(state, cancel),
        Ok(TaskControlResult::Cancelled {
            cleanup_confirmed: true
        })
    );
    assert_eq!(owner.submit_task_control(state, stale), Err(Conflict));
    assert_eq!(row(owner)["status"], "cancelled");
}
