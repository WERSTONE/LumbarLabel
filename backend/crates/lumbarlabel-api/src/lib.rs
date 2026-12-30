pub mod common;
pub mod frame_store;
pub mod history;
pub mod state;
pub mod handlers_analytics;
pub mod handlers_agent;
pub mod handlers_backup;
pub mod handlers_branches;
pub mod handlers_measurements;
pub mod handlers_mcp_config;
pub mod handlers_qc_settings;
pub mod handlers_review;
pub mod handlers_template_library;
pub mod handlers_templates_batch;
pub mod handlers_workspace;
pub mod handlers_history;

#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub mod server;
