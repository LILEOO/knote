use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

#[test]
fn knote_mcp_stdio_proxies_to_live_server_and_enforces_acl() {
    let temp = tempfile::tempdir().unwrap();
    let vault = temp.path().join("vault");
    let rt = temp.path().join("rt");
    fs::create_dir_all(vault.join("projects/p1")).unwrap();
    fs::create_dir_all(&rt).unwrap();
    fs::write(vault.join("projects/p1/note.md"), "# Note\n\nMCP_STDIO_CANARY\n").unwrap();

    let knote_bin = env!("CARGO_BIN_EXE_knote");
    let mut serve = Command::new(knote_bin)
        .args([
            "serve",
            "--vault",
            vault.to_str().unwrap(),
            "--runtime-dir",
            rt.to_str().unwrap(),
            "--http-port",
            "0",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn knote serve");

    let serve_stdout = serve.stdout.take().unwrap();
    let mut serve_reader = BufReader::new(serve_stdout);
    let mut ready_line = String::new();
    serve_reader.read_line(&mut ready_line).unwrap();
    assert!(
        ready_line.starts_with("KNOTE_READY "),
        "expected KNOTE_READY, got: {ready_line}"
    );

    let mut mcp = Command::new(knote_bin)
        .args([
            "mcp",
            "--stdio",
            "--runtime-dir",
            rt.to_str().unwrap(),
            "--no-autolaunch",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn knote mcp --stdio");

    let mut mcp_in = mcp.stdin.take().unwrap();
    let mut mcp_out = BufReader::new(mcp.stdout.take().unwrap());

    let send = |stdin: &mut std::process::ChildStdin,
                stdout: &mut BufReader<std::process::ChildStdout>,
                msg: Value|
     -> Value {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).expect(&format!("invalid JSON-RPC reply: {line}"))
    };

    let init = send(
        &mut mcp_in,
        &mut mcp_out,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "knote-mcp");

    // Notification emits no stdout line
    writeln!(
        mcp_in,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )
    .unwrap();
    mcp_in.flush().unwrap();

    let search = send(
        &mut mcp_in,
        &mut mcp_out,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "vault.search", "arguments": { "query": "MCP_STDIO_CANARY" } }
        }),
    );
    assert_eq!(search["result"]["isError"], false);
    assert!(search["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("projects/p1/note.md"));

    // Denied HumanUI tool via stdio MUST fail with access_denied
    let denied = send(
        &mut mcp_in,
        &mut mcp_out,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "project.upsert_binding",
                "arguments": { "project_id": "p1", "repo_path": "/tmp" }
            }
        }),
    );
    assert_eq!(denied["result"]["isError"], true);
    assert!(denied["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("access_denied"));

    drop(mcp_in);
    let _ = mcp.wait();
    let _ = serve.kill();
    let _ = serve.wait();
}
