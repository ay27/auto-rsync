use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_auto-rsync-lsp")
}

fn send_lsp_msg(stdin: &mut impl Write, val: &Value) {
    let body = serde_json::to_string(val).unwrap();
    write!(stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
    stdin.flush().unwrap();
}

fn read_lsp_msg(reader: &mut BufReader<impl Read>) -> Option<Value> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).ok()?;
        if n == 0 {
            return None;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some(len_str) = trimmed.strip_prefix("Content-Length:") {
            content_length = len_str.trim().parse::<usize>().ok();
        }
    }
    let len = content_length?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

fn write_config(local_dir: &Path, remote_dir: &Path, delete: bool) {
    let zed_dir = local_dir.join(".zed");
    fs::create_dir_all(&zed_dir).unwrap();
    let cfg = json!({
        "onSave": false,
        "onSaveIndividual": true,
        "watchExternal": false,
        "debounceMs": 50,
        "sites": [
            {
                "name": "local-test",
                "localPath": "${workspaceRoot}/",
                "remotePath": format!("{}/", remote_dir.display()),
                "flags": ["-av"],
                "delete": delete,
                "exclude": [".git", ".zed", "*.log"]
            }
        ]
    });
    fs::write(
        zed_dir.join("rsync.json"),
        serde_json::to_string_pretty(&cfg).unwrap(),
    )
    .unwrap();
}

#[test]
fn e2e_cli_full_single_file_exclude_delete_and_dry_run() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_config(local.path(), remote.path(), false);

    fs::create_dir_all(local.path().join("src/nested")).unwrap();
    fs::create_dir_all(local.path().join(".git")).unwrap();
    fs::write(local.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(local.path().join("src/nested/mod.rs"), "pub fn hi() {}\n").unwrap();
    fs::write(local.path().join("debug.log"), "secret log\n").unwrap();
    fs::write(local.path().join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();

    // 1. Dry-run must not copy files
    let out = Command::new(bin())
        .args(["diff-up", "--workspace"])
        .arg(local.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "diff-up failed: {:?}", out);
    assert!(!remote.path().join("src/main.rs").exists());

    // 2. Single-file up preserves nested path
    let out = Command::new(bin())
        .args(["up-file", "src/nested/mod.rs", "--workspace"])
        .arg(local.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "up-file failed: {:?}", out);
    assert_eq!(
        fs::read_to_string(remote.path().join("src/nested/mod.rs")).unwrap(),
        "pub fn hi() {}\n"
    );
    assert!(!remote.path().join("src/main.rs").exists());

    // 3. Single-file up skips excluded file
    let out = Command::new(bin())
        .args(["up-file", "debug.log", "--workspace"])
        .arg(local.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(!remote.path().join("debug.log").exists());

    // 4. Full up copies remaining non-excluded files and preserves extra remote file when delete=false
    fs::write(remote.path().join("extra.txt"), "keep me\n").unwrap();
    let out = Command::new(bin())
        .args(["up", "--workspace"])
        .arg(local.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "up failed: {:?}", out);
    assert!(remote.path().join("src/main.rs").exists());
    assert!(!remote.path().join("debug.log").exists());
    assert!(!remote.path().join(".git/HEAD").exists());
    assert!(remote.path().join("extra.txt").exists());

    // 5. Full up with delete=true removes extra remote file
    write_config(local.path(), remote.path(), true);
    let out = Command::new(bin())
        .args(["up", "--workspace"])
        .arg(local.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(!remote.path().join("extra.txt").exists());

    // 6. Down-file syncs remote edits back to local
    fs::write(remote.path().join("src/main.rs"), "fn main() { println!(\"from remote\"); }\n").unwrap();
    let out = Command::new(bin())
        .args(["down-file", "src/main.rs", "--workspace"])
        .arg(local.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "down-file failed: {:?}", out);
    assert_eq!(
        fs::read_to_string(local.path().join("src/main.rs")).unwrap(),
        "fn main() { println!(\"from remote\"); }\n"
    );
}

#[test]
fn e2e_lsp_did_save_and_clean_shutdown() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_config(local.path(), remote.path(), false);

    fs::create_dir_all(local.path().join("src")).unwrap();
    let target_file = local.path().join("src/hello.txt");
    fs::write(&target_file, "hello from zed lsp\n").unwrap();

    let mut child = Command::new(bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);

    let root_uri = format!("file://{}", local.path().display());
    send_lsp_msg(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "rootUri": root_uri,
                "capabilities": {
                    "window": { "workDoneProgress": true }
                }
            }
        }),
    );

    let init_resp = read_lsp_msg(&mut reader).expect("initialize response");
    assert_eq!(init_resp["id"], 1);
    assert!(init_resp["result"]["capabilities"]["textDocumentSync"]["save"].is_object());

    send_lsp_msg(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "initialized",
            "params": {}
        }),
    );

    let doc_uri = format!("file://{}", target_file.display());
    send_lsp_msg(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didSave",
            "params": {
                "textDocument": { "uri": doc_uri }
            }
        }),
    );

    // Wait for $/progress end and synced file
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_begin = false;
    let mut saw_end = false;
    let mut show_message_count = 0usize;
    while Instant::now() < deadline {
        if let Some(msg) = read_lsp_msg(&mut reader) {
            let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
            if method == "window/workDoneProgress/create" {
                if let Some(id) = msg.get("id").cloned() {
                    send_lsp_msg(
                        &mut stdin,
                        &json!({ "jsonrpc": "2.0", "id": id, "result": null }),
                    );
                }
            } else if method == "window/showMessage" {
                show_message_count += 1;
            } else if method == "$/progress" {
                match msg["params"]["value"]["kind"].as_str() {
                    Some("begin") => saw_begin = true,
                    Some("end") => {
                        saw_end = true;
                        break;
                    }
                    _ => {}
                }
            }
        } else {
            break;
        }
    }

    assert!(saw_begin && saw_end, "expected $/progress begin+end from LSP");
    assert_eq!(
        show_message_count, 0,
        "expected no window/showMessage popup on successful sync"
    );
    let synced_path = remote.path().join("src/hello.txt");
    assert!(synced_path.exists(), "expected synced file at {:?}", synced_path);
    assert_eq!(fs::read_to_string(&synced_path).unwrap(), "hello from zed lsp\n");

    // Clean shutdown
    send_lsp_msg(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "shutdown",
            "params": null
        }),
    );

    loop {
        let msg = read_lsp_msg(&mut reader).expect("shutdown response");
        if msg.get("id") == Some(&json!(99)) {
            break;
        }
    }

    send_lsp_msg(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "exit",
            "params": null
        }),
    );
    drop(stdin);

    let wait_deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(s) => break s,
            None if Instant::now() < wait_deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            None => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("LSP process did not exit within 5s after shutdown/exit");
            }
        }
    };
    assert!(status.success(), "LSP exited with {:?}", status);
}

#[test]
fn e2e_lsp_hot_reloads_on_external_config_edit() {
    let local = TempDir::new().unwrap();
    let remote1 = TempDir::new().unwrap();
    let remote2 = TempDir::new().unwrap();
    write_config(local.path(), remote1.path(), false);

    fs::create_dir_all(local.path().join("src")).unwrap();
    let file_a = local.path().join("src/a.txt");
    let file_b = local.path().join("src/b.txt");
    fs::write(&file_a, "first target\n").unwrap();
    fs::write(&file_b, "second target\n").unwrap();

    let mut child = Command::new(bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);

    send_lsp_msg(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "rootUri": format!("file://{}", local.path().display()),
                "capabilities": { "window": { "workDoneProgress": true } }
            }
        }),
    );
    let _ = read_lsp_msg(&mut reader).expect("initialize response");
    send_lsp_msg(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
    );

    // Save file_a -> remote1
    send_lsp_msg(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didSave",
            "params": { "textDocument": { "uri": format!("file://{}", file_a.display()) } }
        }),
    );
    loop {
        let msg = read_lsp_msg(&mut reader).unwrap();
        if msg.get("method").and_then(|m| m.as_str()) == Some("window/workDoneProgress/create") {
            let id = msg.get("id").cloned().unwrap();
            send_lsp_msg(&mut stdin, &json!({ "jsonrpc": "2.0", "id": id, "result": null }));
        } else if msg.get("method").and_then(|m| m.as_str()) == Some("$/progress")
            && msg["params"]["value"]["kind"] == "end"
        {
            break;
        }
    }
    assert!(remote1.path().join("src/a.txt").exists());

    // Externally edit .zed/rsync.json (without sending didSave for rsync.json)
    std::thread::sleep(Duration::from_millis(20));
    write_config(local.path(), remote2.path(), false);

    // Save file_b -> must hot-reload and sync to remote2
    send_lsp_msg(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didSave",
            "params": { "textDocument": { "uri": format!("file://{}", file_b.display()) } }
        }),
    );
    loop {
        let msg = read_lsp_msg(&mut reader).unwrap();
        if msg.get("method").and_then(|m| m.as_str()) == Some("window/workDoneProgress/create") {
            let id = msg.get("id").cloned().unwrap();
            send_lsp_msg(&mut stdin, &json!({ "jsonrpc": "2.0", "id": id, "result": null }));
        } else if msg.get("method").and_then(|m| m.as_str()) == Some("$/progress")
            && msg["params"]["value"]["kind"] == "end"
        {
            break;
        }
    }
    assert_eq!(
        fs::read_to_string(remote2.path().join("src/b.txt")).unwrap(),
        "second target\n"
    );

    send_lsp_msg(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": null }),
    );
    loop {
        let msg = read_lsp_msg(&mut reader).unwrap();
        if msg.get("id") == Some(&json!(99)) {
            break;
        }
    }
    send_lsp_msg(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
    );
    drop(stdin);

    let wait_deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(s) => break s,
            None if Instant::now() < wait_deadline => std::thread::sleep(Duration::from_millis(50)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("LSP did not exit cleanly");
            }
        }
    };
    assert!(status.success());
}

#[test]
fn e2e_lsp_consecutive_saves_create_fresh_progress_tokens() {
    let local = TempDir::new().unwrap();
    let remote = TempDir::new().unwrap();
    write_config(local.path(), remote.path(), false);

    fs::create_dir_all(local.path().join("src")).unwrap();
    let file_path = local.path().join("src/counter.txt");
    fs::write(&file_path, "save-1\n").unwrap();

    let mut child = Command::new(bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);

    send_lsp_msg(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "rootUri": format!("file://{}", local.path().display()),
                "capabilities": { "window": { "workDoneProgress": true } }
            }
        }),
    );
    let _ = read_lsp_msg(&mut reader).expect("initialize response");
    send_lsp_msg(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
    );

    let mut created_tokens = Vec::new();
    let mut show_message_count = 0usize;

    for payload in ["save-1\n", "save-2-updated\n"] {
        fs::write(&file_path, payload).unwrap();
        send_lsp_msg(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": { "textDocument": { "uri": format!("file://{}", file_path.display()) } }
            }),
        );

        let mut saw_create = false;
        let mut saw_begin = false;
        let mut saw_end = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let msg = read_lsp_msg(&mut reader).unwrap();
            let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
            if method == "window/workDoneProgress/create" {
                saw_create = true;
                if let Some(tok) = msg["params"]["token"].as_str() {
                    created_tokens.push(tok.to_string());
                }
                let id = msg.get("id").cloned().unwrap();
                send_lsp_msg(&mut stdin, &json!({ "jsonrpc": "2.0", "id": id, "result": null }));
            } else if method == "window/showMessage" {
                show_message_count += 1;
            } else if method == "$/progress" {
                match msg["params"]["value"]["kind"].as_str() {
                    Some("begin") => saw_begin = true,
                    Some("end") => {
                        saw_end = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        assert!(
            saw_create && saw_begin && saw_end,
            "expected create+begin+end for payload {:?}",
            payload
        );
        assert_eq!(
            fs::read_to_string(remote.path().join("src/counter.txt")).unwrap(),
            payload
        );
    }

    assert_eq!(created_tokens.len(), 2);
    assert_ne!(
        created_tokens[0], created_tokens[1],
        "each sync run must use a fresh progress token"
    );
    assert_eq!(show_message_count, 0);

    send_lsp_msg(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": null }),
    );
    loop {
        let msg = read_lsp_msg(&mut reader).unwrap();
        if msg.get("id") == Some(&json!(99)) {
            break;
        }
    }
    send_lsp_msg(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
    );
    drop(stdin);

    let wait_deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(s) => break s,
            None if Instant::now() < wait_deadline => std::thread::sleep(Duration::from_millis(50)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("LSP did not exit cleanly");
            }
        }
    };
    assert!(status.success());
}
