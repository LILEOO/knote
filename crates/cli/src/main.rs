mod proxy;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use knote_core::CoreApp;
use proxy::{default_runtime_dir, UdsClient};

#[derive(Parser)]
#[command(name = "knote", version, about = "Knote CLI & UDS proxy")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Read and list Vault notes through the running Knote host.
    Vault {
        #[command(subcommand)]
        command: VaultCommands,
    },
    /// List, create, approve, or reject atomic multi-op proposals.
    Proposal {
        #[command(subcommand)]
        command: ProposalCommands,
    },
    /// Start the standard MCP JSON-RPC 2.0 server over stdio, proxying to Knote.app.
    Mcp {
        #[arg(long, default_value_t = true)]
        stdio: bool,
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        no_autolaunch: bool,
    },
    /// Run a headless Knote Core UDS + local HTTP server (for dev and E2E testing).
    Serve {
        #[arg(long, env = "KNOTE_VAULT_ROOT")]
        vault: PathBuf,
        #[arg(long, env = "KNOTE_RUNTIME_DIR")]
        runtime_dir: Option<PathBuf>,
        #[arg(long, env = "KNOTE_HTTP_PORT", default_value_t = 0)]
        http_port: u16,
    },
}

#[derive(Subcommand)]
enum VaultCommands {
    /// List Vault tree entries (omits hard-deny paths).
    List {
        #[arg(long)]
        dir: Option<String>,
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        no_autolaunch: bool,
    },
    /// Read a note document (returns JSON with path, content, sha256, readonly_protected).
    Read {
        rel_path: String,
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        no_autolaunch: bool,
    },
}

#[derive(Subcommand)]
enum ProposalCommands {
    /// List proposals (optionally filtered by status: pending | approved | rejected).
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        no_autolaunch: bool,
    },
    /// Create a proposal from JSON operations.
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        rationale: String,
        #[arg(long)]
        ops_json: Option<String>,
        #[arg(long)]
        ops_file: Option<PathBuf>,
        #[arg(long)]
        source_refs_json: Option<String>,
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        no_autolaunch: bool,
    },
    /// Approve a pending proposal (requires explicit --confirm-human).
    Approve {
        id: String,
        #[arg(long)]
        confirm_human: bool,
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        no_autolaunch: bool,
    },
    /// Reject a pending proposal (requires explicit --confirm-human).
    Reject {
        id: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        confirm_human: bool,
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        no_autolaunch: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Vault { command } => match command {
            VaultCommands::List {
                dir,
                runtime_dir,
                no_autolaunch,
            } => {
                let client = UdsClient::new(
                    runtime_dir.unwrap_or_else(default_runtime_dir),
                    no_autolaunch,
                );
                let query = match dir {
                    Some(d) if !d.is_empty() => {
                        format!("/api/v1/vault/tree?dir={}", UdsClient::encode_query_value(&d))
                    }
                    _ => "/api/v1/vault/tree".to_string(),
                };
                print_json(client.get_json(&query).await)
            }
            VaultCommands::Read {
                rel_path,
                runtime_dir,
                no_autolaunch,
            } => {
                let client = UdsClient::new(
                    runtime_dir.unwrap_or_else(default_runtime_dir),
                    no_autolaunch,
                );
                let query = format!(
                    "/api/v1/vault/note?path={}",
                    UdsClient::encode_query_value(&rel_path)
                );
                print_json(client.get_json(&query).await)
            }
        },
        Commands::Proposal { command } => match command {
            ProposalCommands::List {
                status,
                runtime_dir,
                no_autolaunch,
            } => {
                let client = UdsClient::new(
                    runtime_dir.unwrap_or_else(default_runtime_dir),
                    no_autolaunch,
                );
                let query = match status {
                    Some(s) if !s.trim().is_empty() => format!(
                        "/api/v1/proposals?status={}",
                        UdsClient::encode_query_value(s.trim())
                    ),
                    _ => "/api/v1/proposals".to_string(),
                };
                print_json(client.get_json(&query).await)
            }
            ProposalCommands::Create {
                title,
                rationale,
                ops_json,
                ops_file,
                source_refs_json,
                runtime_dir,
                no_autolaunch,
            } => {
                run_proposal_create(
                    title,
                    rationale,
                    ops_json,
                    ops_file,
                    source_refs_json,
                    runtime_dir.unwrap_or_else(default_runtime_dir),
                    no_autolaunch,
                )
                .await
            }
            ProposalCommands::Approve {
                id,
                confirm_human,
                runtime_dir,
                no_autolaunch,
            } => {
                let client = UdsClient::new(
                    runtime_dir.unwrap_or_else(default_runtime_dir),
                    no_autolaunch,
                );
                let path = format!(
                    "/api/v1/proposals/{}/approve",
                    UdsClient::encode_query_value(&id)
                );
                let res = if confirm_human {
                    client.post_json_as_human(&path, None).await
                } else {
                    client.post_json(&path, None, Some("agent")).await
                };
                print_json(res)
            }
            ProposalCommands::Reject {
                id,
                reason,
                confirm_human,
                runtime_dir,
                no_autolaunch,
            } => {
                let client = UdsClient::new(
                    runtime_dir.unwrap_or_else(default_runtime_dir),
                    no_autolaunch,
                );
                let path = format!(
                    "/api/v1/proposals/{}/reject",
                    UdsClient::encode_query_value(&id)
                );
                let payload = serde_json::json!({ "reason": reason });
                let res = if confirm_human {
                    client.post_json_as_human(&path, Some(&payload)).await
                } else {
                    client.post_json(&path, Some(&payload), Some("agent")).await
                };
                print_json(res)
            }
        },
        Commands::Mcp {
            stdio: _,
            runtime_dir,
            no_autolaunch,
        } => {
            run_mcp_stdio(
                runtime_dir.unwrap_or_else(default_runtime_dir),
                no_autolaunch,
            )
            .await
        }
        Commands::Serve {
            vault,
            runtime_dir,
            http_port,
        } => run_serve(vault, runtime_dir.unwrap_or_else(default_runtime_dir), http_port).await,
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn print_json(res: Result<serde_json::Value, String>) -> Result<(), String> {
    let val = res?;
    let out = serde_json::to_string_pretty(&val).map_err(|e| format!("serialize error: {e}"))?;
    println!("{out}");
    Ok(())
}

async fn run_proposal_create(
    title: String,
    rationale: String,
    ops_json: Option<String>,
    ops_file: Option<PathBuf>,
    source_refs_json: Option<String>,
    runtime_dir: PathBuf,
    no_autolaunch: bool,
) -> Result<(), String> {
    let ops_raw = match (ops_json, ops_file) {
        (Some(raw), None) => raw,
        (None, Some(path)) => std::fs::read_to_string(&path)
            .map_err(|e| format!("failed to read ops file '{}': {e}", path.display()))?,
        _ => return Err("specify exactly one of --ops-json or --ops-file".into()),
    };
    let ops: serde_json::Value =
        serde_json::from_str(&ops_raw).map_err(|e| format!("invalid ops JSON: {e}"))?;
    let source_refs: serde_json::Value = match source_refs_json {
        Some(raw) => serde_json::from_str(&raw)
            .map_err(|e| format!("invalid source-refs JSON: {e}"))?,
        None => serde_json::json!([]),
    };
    let payload = serde_json::json!({
        "title": title,
        "rationale": rationale,
        "ops": ops,
        "source_refs": source_refs,
    });
    let client = UdsClient::new(runtime_dir, no_autolaunch);
    print_json(
        client
            .post_json("/api/v1/proposals", Some(&payload), Some("agent"))
            .await,
    )
}

async fn run_mcp_stdio(runtime_dir: PathBuf, no_autolaunch: bool) -> Result<(), String> {
    use std::io::BufRead;

    let client = UdsClient::new(runtime_dir, no_autolaunch);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Result<String, String>>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(text) => {
                    if tx.send(Ok(text)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(format!("failed to read stdin: {e}")));
                    break;
                }
            }
        }
    });

    let mut stdout = std::io::stdout();

    while let Some(line_res) = rx.recv().await {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let payload: serde_json::Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                let _ = writeln!(stdout, "{err_resp}");
                let _ = stdout.flush();
                continue;
            }
        };

        match client.post_mcp(&payload).await {
            Ok(Some(resp)) => {
                let line_out =
                    serde_json::to_string(&resp).map_err(|e| format!("serialize error: {e}"))?;
                writeln!(stdout, "{line_out}")
                    .map_err(|e| format!("failed to write stdout: {e}"))?;
                stdout
                    .flush()
                    .map_err(|e| format!("failed to flush stdout: {e}"))?;
            }
            Ok(None) => {}
            Err(msg) => {
                let id = payload.get("id").cloned().unwrap_or(serde_json::Value::Null);
                let err_resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32000, "message": msg }
                });
                writeln!(stdout, "{err_resp}")
                    .map_err(|e| format!("failed to write stdout: {e}"))?;
                stdout
                    .flush()
                    .map_err(|e| format!("failed to flush stdout: {e}"))?;
            }
        }
    }

    Ok(())
}

async fn run_serve(vault: PathBuf, runtime_dir: PathBuf, http_port: u16) -> Result<(), String> {
    let shadow_db_path = runtime_dir.join("shadow.sqlite");
    let extra_deny = knote_core::parse_env_path_list("KNOTE_EXTRA_DENY_PATHS");
    let extra_protected = knote_core::parse_env_path_list("KNOTE_PROTECTED_PATHS");
    let app = CoreApp::with_shadow_db(vault, extra_deny, extra_protected, &shadow_db_path)
        .map_err(|e| e.to_string())?;
    let graph = app.graph().clone();
    let _ = tokio::task::spawn_blocking(move || graph.full_reindex())
        .await
        .map_err(|e| format!("reindex join error: {e}"))?
        .map_err(|e| e.to_string())?;
    let _watcher = app
        .graph()
        .start_watcher(app.events().clone())
        .map_err(|e| e.to_string())?;
    let _sleep_ticker = app.sleep().clone().start_background_ticker();

    let handle = app
        .start_uds_server_with_port(&runtime_dir, http_port)
        .await
        .map_err(|e| e.to_string())?;

    let ready_json =
        serde_json::to_string(&handle.info).map_err(|e| format!("serialize ready info: {e}"))?;
    println!("KNOTE_READY {ready_json}");
    let _ = std::io::stdout().flush();

    wait_for_shutdown().await;
    handle.shutdown().await;
    Ok(())
}

async fn wait_for_shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
