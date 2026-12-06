//! Deterministic route HTML for the existing Rel.AI 1.3.0 Dashboard.
//! No HTTP routing, native permissions, or user state changes.
#![forbid(unsafe_code)]

pub mod about;

pub mod about_route;

pub mod appearance;

pub mod home_projects;

pub mod technical_checks;

pub mod workspace_catalog;

pub mod task_list_chrome;

pub mod retained_task_row;

pub mod retained_task_info;

pub mod retained_task_plan;

pub mod retained_task_activity;

pub mod retained_task_changes;

pub mod connection_local_transport;
