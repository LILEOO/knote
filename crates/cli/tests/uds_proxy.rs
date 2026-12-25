use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use knote_core::{CoreApp, RUNTIME_JSON_NAME};
use tempfile::TempDir;

#[tokio::test]
async fn cli_proxies_vault_list_and_read_over_uds_with_0600_runtime_json() {
    let vault_dir = TempDir::new().unwrap();
    let runtime_dir = TempDir::new().unwrap();

    fs::create_dir_all(vault_dir.path().join("秘钥存储")).unwrap();
    fs::write(vault_dir.path().join("秘钥存储/keys.md"), "SECRET_TOKEN").unwrap();

    fs::create_dir_all(vault_dir.path().join("2026平台迁移")).unwrap();
    let rel_note = "2026平台迁移/4. 现场对接与陈工沟通录音.md";
    let note_content = "# 现场对接\n陈工确认域名切换方案";
    fs::write(vault_dir.path().join(rel_note), note_content).unwrap();

    let app = CoreApp::new(vault_dir.path().to_path_buf(), vec![], vec![]).unwrap();
    let handle = app.start_uds_server(runtime_dir.path()).await.unwrap();

    // Verify runtime.json permissions are strictly 0600
    let runtime_json_path = runtime_dir.path().join(RUNTIME_JSON_NAME);
    let mode = fs::metadata(&runtime_json_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "runtime.json must be mode 0600, got {:o}", mode);

    let bin = env!("CARGO_BIN_EXE_knote");
    let runtime_arg = runtime_dir.path().to_path_buf();

    // Run `knote vault list` on blocking thread so tokio runtime stays responsive to UDS requests.
    let list_out = tokio::task::spawn_blocking(move || {
        Command::new(bin)
            .args(["vault", "list", "--no-autolaunch", "--runtime-dir"])
            .arg(&runtime_arg)
            .output()
            .expect("run knote vault list")
    })
    .await
    .unwrap();

    assert!(
        list_out.status.success(),
        "knote vault list failed: {}",
        String::from_utf8_lossy(&list_out.stderr)
    );
    let list_stdout = String::from_utf8(list_out.stdout).unwrap();
    assert!(
        !list_stdout.contains("秘钥存储"),
        "hard-deny dir leaked in CLI list output: {list_stdout}"
    );
    assert!(
        list_stdout.contains("4. 现场对接与陈工沟通录音.md"),
        "expected CJK note in CLI list output: {list_stdout}"
    );

    // Run `knote vault read`
    let runtime_arg2 = runtime_dir.path().to_path_buf();
    let read_out = tokio::task::spawn_blocking(move || {
        Command::new(bin)
            .args([
                "vault",
                "read",
                rel_note,
                "--no-autolaunch",
                "--runtime-dir",
            ])
            .arg(&runtime_arg2)
            .output()
            .expect("run knote vault read")
    })
    .await
    .unwrap();

    assert!(
        read_out.status.success(),
        "knote vault read failed: {}",
        String::from_utf8_lossy(&read_out.stderr)
    );
    let read_json: serde_json::Value = serde_json::from_slice(&read_out.stdout).unwrap();
    assert_eq!(read_json["path"].as_str(), Some(rel_note));
    assert_eq!(read_json["content"].as_str(), Some(note_content));
    assert_eq!(read_json["sha256"].as_str().map(|s| s.len()), Some(64));

    // Verify reading hard-deny path via CLI is rejected
    let runtime_arg3 = runtime_dir.path().to_path_buf();
    let deny_out = tokio::task::spawn_blocking(move || {
        Command::new(bin)
            .args([
                "vault",
                "read",
                "秘钥存储/keys.md",
                "--no-autolaunch",
                "--runtime-dir",
            ])
            .arg(&runtime_arg3)
            .output()
            .expect("run knote vault read denied")
    })
    .await
    .unwrap();
    assert!(!deny_out.status.success(), "reading hard-deny path must fail");

    handle.shutdown().await;
    assert!(!runtime_json_path.exists(), "runtime.json should be cleaned on shutdown");
}
