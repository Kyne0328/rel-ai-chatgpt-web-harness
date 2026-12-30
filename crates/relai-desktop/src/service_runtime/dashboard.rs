//! Enter the existing service owner's serialized gate only for the private
//! request. A human can leave the native chooser open without blocking Stop.
use super::{NativeServiceOwner, Ordering, ServiceResources, ServiceSupervisor};
use relai_mcp::desktop_service::{
    DashboardSave, PreparedProject, ProjectChange, TaskCursor, TaskPage,
};
use std::path::PathBuf;

impl NativeServiceOwner {
    fn with_dashboard<T>(
        &self,
        f: impl FnOnce(&mut ServiceSupervisor) -> Result<T, DashboardSave>,
    ) -> Result<T, DashboardSave> {
        let _operation = self.operation.try_lock().map_err(|_| DashboardSave::Busy)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DashboardSave::Unavailable);
        }
        let mut active = self.active.try_lock().map_err(|_| DashboardSave::Busy)?;
        f(active.as_mut().ok_or(DashboardSave::Unavailable)?)
    }

    pub fn task_history(
        &self,
        resources: &ServiceResources,
        cursor: Option<TaskCursor>,
    ) -> Result<TaskPage, DashboardSave> {
        self.with_dashboard(|s| s.task_history(&resources.state_dir, cursor))
    }

    pub fn prepare_project(
        &self,
        resources: &ServiceResources,
        request: ProjectChange,
    ) -> Result<PreparedProject, DashboardSave> {
        self.with_dashboard(|s| s.prepare_project(&resources.state_dir, request))
    }

    pub fn save_project(
        &self,
        resources: &ServiceResources,
        prepared: PreparedProject,
        selected: Option<PathBuf>,
    ) -> DashboardSave {
        self.with_dashboard(|s| Ok(s.save_project(&resources.state_dir, prepared, selected)))
            .unwrap_or_else(|e| e)
    }

    pub fn set_project_access(
        &self,
        resources: &ServiceResources,
        expected: bool,
        enabled: bool,
    ) -> DashboardSave {
        self.with_dashboard(|s| Ok(s.set_project_access(&resources.state_dir, expected, enabled)))
            .unwrap_or_else(|e| e)
    }
}
