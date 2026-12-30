//! Enter the existing service owner's serialized gate only for the private
//! request. A human can leave the native chooser open without blocking Stop.
use super::{NativeServiceOwner, Ordering, ServiceResources, ServiceSupervisor};
use relai_mcp::desktop_service::{
    BrowserStatus, DashboardSave, DevicePolicy, PreparedProject, PreparedTaskControl,
    ProjectChange, RecentActivity, RunningCommands, TaskChanges, TaskChangesRequest, TaskControl,
    TaskControlResult, TaskCursor, TaskPage,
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

    // Closing sets the flag before waiting for this lock. A completed view
    // can be discarded in that case; a completed mutation must not be.
    fn read_dashboard_view<T>(
        &self,
        read: impl FnOnce(&mut ServiceSupervisor) -> Result<T, DashboardSave>,
    ) -> Result<T, DashboardSave> {
        self.with_dashboard(|service| {
            let view = read(service)?;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DashboardSave::Unavailable);
            }
            Ok(view)
        })
    }

    pub fn recent_activity(
        &self,
        resources: &ServiceResources,
    ) -> Result<RecentActivity, DashboardSave> {
        self.read_dashboard_view(|s| s.recent_activity(&resources.state_dir))
    }

    pub fn monthly_analytics(&self, resources: &ServiceResources, month: &str)
        -> Result<relai_mcp::desktop_service::MonthlyAnalytics, DashboardSave>
    {
        self.read_dashboard_view(|s| s.monthly_analytics(&resources.state_dir, month))
    }

    pub fn task_history(
        &self,
        resources: &ServiceResources,
        cursor: Option<TaskCursor>,
    ) -> Result<TaskPage, DashboardSave> {
        self.with_dashboard(|s| s.task_history(&resources.state_dir, cursor))
    }

    pub fn task_changes(
        &self,
        resources: &ServiceResources,
        request: TaskChangesRequest,
    ) -> Result<TaskChanges, DashboardSave> {
        self.with_dashboard(|s| s.task_changes(&resources.state_dir, request))
    }

    pub fn prepare_task_control(
        &self,
        resources: &ServiceResources,
        request: TaskControl,
    ) -> Result<PreparedTaskControl, DashboardSave> {
        self.with_dashboard(|s| s.prepare_task_control(&resources.state_dir, request))
    }

    pub fn submit_task_control(
        &self,
        resources: &ServiceResources,
        prepared: PreparedTaskControl,
    ) -> TaskControlResult {
        self.with_dashboard(|s| s.submit_task_control(&resources.state_dir, prepared))
            .unwrap_or_else(Into::into)
    }

    pub fn browser_status(
        &self,
        resources: &ServiceResources,
        alias: &str,
    ) -> Result<BrowserStatus, DashboardSave> {
        self.with_dashboard(|s| s.browser_status(&resources.state_dir, alias))
    }

    pub fn running_commands(
        &self,
        resources: &ServiceResources,
        alias: &str,
    ) -> Result<RunningCommands, DashboardSave> {
        self.read_dashboard_view(|s| s.running_commands(&resources.state_dir, alias))
    }

    pub fn device_policy(
        &self,
        resources: &ServiceResources,
    ) -> Result<DevicePolicy, DashboardSave> {
        self.read_dashboard_view(|s| s.device_policy(&resources.state_dir))
    }

    pub fn tool_catalog(
        &self,
        resources: &ServiceResources,
    ) -> Result<Vec<relai_mcp::desktop_service::CatalogTool>, DashboardSave> {
        self.read_dashboard_view(|s| s.tool_catalog(&resources.state_dir))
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

    pub fn installed_extensions(
        &self,
        resources: &ServiceResources,
    ) -> Result<Vec<relai_mcp::desktop_service::InstalledExtension>, DashboardSave> {
        self.read_dashboard_view(|s| s.installed_extensions(&resources.state_dir))
    }

    pub fn set_diagnostic_telemetry(
        &self,
        resources: &ServiceResources,
        expected: bool,
        enabled: bool,
    ) -> DashboardSave {
        self.with_dashboard(|s| {
            Ok(s.set_diagnostic_telemetry(&resources.state_dir, expected, enabled))
        })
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
