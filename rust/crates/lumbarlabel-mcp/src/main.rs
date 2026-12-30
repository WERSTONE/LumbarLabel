//! LumbarLabel MCP server (stdio, newline-delimited JSON-RPC 2.0).

mod instructions;
mod server;
mod tool_defs;
mod tools;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::process::ExitCode;

use crate::server::Server;

fn print_help() {
    println!(
        r#"lumbarlabel-mcp {version}
LumbarLabel MCP server (stdio, newline-delimited JSON-RPC 2.0).

USAGE:
    lumbarlabel-mcp [OPTIONS]

OPTIONS:
    --stdio                 Run the MCP stdio server (default; accepted for clients)
    --data-root <PATH>      Override the data root for this process only
    --help, -h              Print this help and exit
    --version, -V           Print the version and exit

ENVIRONMENT:
    LUMBARLABEL_DATA_ROOT      Data root when --data-root is not provided
    LUMBARLABEL_CONFIG_DIR     Config directory (settings.json)
    LUMBARLABEL_ALLOW_ANY_PATH Allow subjects outside the data root (1/true/yes/on)

TOOLS (21):
    {tools}

All writes create review_state="draft" (source="llm") and never auto-confirm.
stdout carries only MCP protocol JSON; diagnostics go to stderr."#,
        version = lumbarlabel_core::version(),
        tools = tool_defs::tool_names().join(", ")
    );
}

fn print_version() {
    println!("lumbarlabel-mcp {}", lumbarlabel_core::version());
}

fn main() -> ExitCode {
    let mut data_root: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--stdio" => {}
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                print_version();
                return ExitCode::SUCCESS;
            }
            "--data-root" => match args.next() {
                Some(value) if !value.is_empty() => data_root = Some(PathBuf::from(value)),
                _ => {
                    eprintln!("lumbarlabel-mcp: --data-root requires a path");
                    return ExitCode::from(2);
                }
            },
            other if other.starts_with("--data-root=") => {
                let value = other["--data-root=".len()..].to_string();
                if value.is_empty() {
                    eprintln!("lumbarlabel-mcp: --data-root requires a path");
                    return ExitCode::from(2);
                }
                data_root = Some(PathBuf::from(value));
            }
            other => {
                eprintln!("lumbarlabel-mcp: unknown option: {other}");
                eprintln!("Run `lumbarlabel-mcp --help` for usage.");
                return ExitCode::from(2);
            }
        }
    }
    let server = Server::new(data_root);
    if let Err(err) = server::run_stdio(&server) {
        eprintln!("lumbarlabel-mcp: stdio error: {err}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
