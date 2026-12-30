//! Task-wide actions only. No task title or other untrusted text enters
//! the OS confirmation; its identity comes from the live service's history.
use super::{Backend, DASHBOARD, dashboard_document, project_access::native_confirm};
use relai_mcp::desktop_service::{TaskControl, TaskControlResult};
use std::sync::{Arc, Mutex};
use tauri::{State, WebviewWindow};

fn trusted(window: &WebviewWindow) -> bool {
    window.label() == DASHBOARD && window.url().is_ok_and(|url| dashboard_document(&url))
}

#[tauri::command]
pub(crate) async fn desktop_task_control(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    request: TaskControl,
) -> Result<TaskControlResult, ()> {
    if !trusted(&window) {
        return Err(());
    }
    let Some(resources) = backend.service_resources.clone() else {
        return Ok(TaskControlResult::Unavailable);
    };
    let owner = Arc::clone(&backend.service);
    tauri::async_runtime::spawn_blocking(move || {
        // Never hold the service gate while the user considers a prompt.
        static CONFIRMING: Mutex<()> = Mutex::new(());
        let Ok(_guard) = CONFIRMING.try_lock() else {
            return Ok(TaskControlResult::Busy);
        };
        let prepared = match owner.prepare_task_control(&resources, request) {
            Ok(prepared) => prepared,
            Err(state) => return Ok(state.into()),
        };
        let (title, question, accept) = prepared.prompt();
        let result = confirmed_task_control(
            || native_confirm(&window, title, &question, accept),
            || trusted(&window),
            || owner.submit_task_control(&resources, prepared),
        );
        if !trusted(&window) {
            return Err(());
        }
        Ok(result)
    })
    .await
    .map_err(|_| ())?
}

fn confirmed_task_control(
    confirm: impl FnOnce() -> Result<bool, ()>,
    trusted: impl Fn() -> bool,
    submit: impl FnOnce() -> TaskControlResult,
) -> TaskControlResult {
    if !trusted() {
        return TaskControlResult::Unavailable;
    }
    match confirm() {
        Ok(false) => TaskControlResult::Declined,
        Ok(true) if trusted() => submit(),
        _ => TaskControlResult::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn no_action_without_live_parent_and_native_approval() {
        for (before, answer, after, expected) in [
            (false, Ok(true), true, TaskControlResult::Unavailable),
            (true, Err(()), true, TaskControlResult::Unavailable),
            (true, Ok(false), true, TaskControlResult::Declined),
            (true, Ok(true), false, TaskControlResult::Unavailable),
            (true, Ok(true), true, TaskControlResult::NoRunningActions),
        ] {
            let parent = Cell::new(before);
            let mut sent = 0;
            let result = confirmed_task_control(
                || {
                    assert!(before);
                    parent.set(after);
                    answer
                },
                || parent.get(),
                || {
                    sent += 1;
                    TaskControlResult::NoRunningActions
                },
            );
            assert_eq!(result, expected);
            assert_eq!(sent, usize::from(before && answer == Ok(true) && after));
        }
    }
}
