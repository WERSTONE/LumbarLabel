use std::sync::Arc;

use clap::Parser;
use lumbarlabel_api::server;
use lumbarlabel_api::state::ApiState;

fn parse_host(value: &str) -> Result<String, String> {
    if value == "127.0.0.1" || value == "localhost" {
        Ok(value.to_string())
    } else {
        Err("the API sidecar only binds loopback addresses (--host 127.0.0.1)".to_string())
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "lumbarlabel-api",
    version,
    about = "Run the local LumbarLabel HTTP API sidecar (loopback only)."
)]
struct Cli {
    /// Loopback host to bind (default: 127.0.0.1)
    #[arg(long, default_value = "127.0.0.1", value_parser = parse_host)]
    host: String,
    /// Port to listen on, 0 for an ephemeral port (default: 8765)
    #[arg(long, default_value_t = 8765)]
    port: u16,
    /// Subject data root (default: LUMBARLABEL_DATA_ROOT or saved setting)
    #[arg(long = "data-root")]
    data_root: Option<String>,
    /// Optional static frontend directory (e.g. frontend/dist)
    #[arg(long = "static")]
    static_dir: Option<String>,
    /// Logging level (accepted for compatibility; default: INFO)
    #[arg(long = "log-level", default_value = "INFO")]
    log_level: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let _ = &cli.log_level;
    let state = Arc::new(ApiState::new(
        cli.data_root.as_deref(),
        cli.static_dir.as_deref(),
    ));
    let result = server::serve(Arc::clone(&state), &cli.host, cli.port).await;
    state.shutdown().await;
    result
}
