pub mod app_settings;
pub mod export_history;
pub mod geometry;
pub mod json_util;
pub mod mcp_config;
pub mod models;
pub mod paths;
pub mod qc_settings;
pub mod series;
pub mod session;
pub mod store;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
pub mod backup;
pub mod export;
pub mod guidance;
pub mod imaging;
pub mod mcp_candidates;
pub mod mcp_chain;
pub mod mcp_data;
pub mod mcp_guide;
pub mod qc;
pub mod repeatability;
pub mod template_library;
pub mod tracking;
pub mod agent;

pub mod mcp_ops;

pub mod mcp_drafts;

pub mod mcp_render;

pub mod mcp_frame_render;

pub mod mcp_tracking;
pub mod spine_localize;
pub mod spine_enhance;
pub mod template_fit;
