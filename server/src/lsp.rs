use crate::config::{config_fingerprint, load_config, ConfigFingerprint};
use crate::rsync::{Direction, SyncScope};
use crate::sync_engine::{EventSink, SyncEngine, SyncEvent};
use crate::watcher::ExternalWatcher;
use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

pub fn run_lsp() -> Result<(), String> {
    let (connection, io_threads) = Connection::stdio();

    let (init_id, init_params_val) = connection
        .initialize_start()
        .map_err(|e| format!("LSP initialize_start failed: {}", e))?;

    let workspace_root = extract_workspace_root(&init_params_val)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let client_supports_progress = init_params_val
        .get("capabilities")
        .and_then(|c| c.get("window"))
        .and_then(|w| w.get("workDoneProgress"))
        .and_then(|b| b.as_bool())
        .unwrap_or(false);

    let initial_overlay = init_params_val.get("initializationOptions").cloned();

    let server_capabilities = json!({
        "capabilities": {
            "textDocumentSync": {
                "openClose": true,
                "change": 0,
                "save": {
                    "includeText": false
                }
            },
            "codeActionProvider": true,
            "executeCommandProvider": {
                "commands": [
                    "zed-rsync.syncUp",
                    "zed-rsync.syncUpFile",
                    "zed-rsync.syncDown",
                    "zed-rsync.diffUp",
                    "zed-rsync.togglePause"
                ]
            }
        },
        "serverInfo": {
            "name": "zed-rsync-lsp",
            "version": env!("CARGO_PKG_VERSION")
        }
    });

    connection
        .initialize_finish(init_id, server_capabilities)
        .map_err(|e| format!("LSP initialize_finish failed: {}", e))?;

    let initial_cfg = match load_config(&workspace_root, initial_overlay.as_ref()) {
        Ok(cfg) => cfg,
        Err(err) => {
            send_log(&connection, true, &format!("zed-rsync config error: {}", err));
            send_show_message(&connection, true, &format!("zed-rsync config error: {}", err));
            None
        }
    };

    let created_tokens = Arc::new(Mutex::new(HashSet::<String>::new()));
    let next_req_id = Arc::new(AtomicI32::new(1));
    let sender = connection.sender.clone();
    let tokens_for_sink = Arc::clone(&created_tokens);
    let req_id_for_sink = Arc::clone(&next_req_id);

    let sink: EventSink = Arc::new(move |event| match event {
        SyncEvent::ProgressBegin {
            token,
            title,
            message,
        } => {
            if !client_supports_progress {
                return;
            }
            ensure_progress_token(&sender, &tokens_for_sink, &req_id_for_sink, &token);
            let _ = sender.send(Message::Notification(Notification::new(
                "$/progress".to_string(),
                json!({
                    "token": token,
                    "value": {
                        "kind": "begin",
                        "title": title,
                        "message": message,
                        "cancellable": false
                    }
                }),
            )));
        }
        SyncEvent::ProgressEnd { token, message } => {
            if !client_supports_progress {
                return;
            }
            let _ = sender.send(Message::Notification(Notification::new(
                "$/progress".to_string(),
                json!({
                    "token": token,
                    "value": {
                        "kind": "end",
                        "message": message
                    }
                }),
            )));
        }
        SyncEvent::Log { is_error, message } => {
            let msg_type = if is_error { 1 } else { 3 };
            let _ = sender.send(Message::Notification(Notification::new(
                "window/logMessage".to_string(),
                json!({
                    "type": msg_type,
                    "message": message
                }),
            )));
        }
        SyncEvent::Notify { is_error, message } => {
            let msg_type = if is_error { 1 } else { 3 };
            let _ = sender.send(Message::Notification(Notification::new(
                "window/showMessage".to_string(),
                json!({
                    "type": msg_type,
                    "message": message
                }),
            )));
        }
    });

    let engine = Arc::new(SyncEngine::new(
        workspace_root.clone(),
        initial_cfg.clone(),
        sink,
    ));

    let mut overlay = initial_overlay;
    let mut last_fingerprint = config_fingerprint(&workspace_root);
    let mut watcher: Option<ExternalWatcher> = start_watcher_if_enabled(
        initial_cfg.as_ref(),
        Arc::clone(&engine),
        &connection,
    );

    if let Some(cfg) = &initial_cfg {
        send_log(
            &connection,
            false,
            &format!("zed-rsync active:\n{}", engine.config_summary()),
        );
        let _ = cfg;
    }

    for msg in &connection.receiver {
        match msg {
            Message::Request(req) => {
                if connection
                    .handle_shutdown(&req)
                    .map_err(|e| format!("LSP shutdown error: {}", e))?
                {
                    break;
                }
                if req.method == "workspace/executeCommand" {
                    maybe_hot_reload_config(
                        &workspace_root,
                        overlay.as_ref(),
                        &engine,
                        &mut watcher,
                        &connection,
                        &mut last_fingerprint,
                    );
                }
                handle_request(&connection, &req, &engine);
            }
            Message::Notification(notif) => match notif.method.as_str() {
                "textDocument/didSave" => {
                    if let Some(path) = extract_text_doc_path(&notif.params) {
                        if is_config_file(&path, &workspace_root) {
                            last_fingerprint = config_fingerprint(&workspace_root);
                            reload_config_and_watcher(
                                &workspace_root,
                                overlay.as_ref(),
                                &engine,
                                &mut watcher,
                                &connection,
                            );
                        } else {
                            maybe_hot_reload_config(
                                &workspace_root,
                                overlay.as_ref(),
                                &engine,
                                &mut watcher,
                                &connection,
                                &mut last_fingerprint,
                            );
                            engine.enqueue_save(&path);
                        }
                    }
                }
                "workspace/didChangeConfiguration" => {
                    if let Some(settings) = notif.params.get("settings") {
                        overlay = Some(settings.clone());
                        last_fingerprint = config_fingerprint(&workspace_root);
                        reload_config_and_watcher(
                            &workspace_root,
                            overlay.as_ref(),
                            &engine,
                            &mut watcher,
                            &connection,
                        );
                    }
                }
                _ => {}
            },
            Message::Response(_) => {
                // Responses to server-initiated window/workDoneProgress/create requests.
            }
        }
    }

    drop(watcher);
    engine.cancel_all();
    drop(engine);
    drop(connection);

    io_threads
        .join()
        .map_err(|e| format!("LSP IO thread join failed: {}", e))?;
    Ok(())
}

fn handle_request(connection: &Connection, req: &Request, engine: &Arc<SyncEngine>) {
    match req.method.as_str() {
        "textDocument/codeAction" => {
            let result = match engine.get_config() {
                Some(cfg) if cfg.code_actions => {
                    let uri = req
                        .params
                        .get("textDocument")
                        .and_then(|td| td.get("uri"))
                        .and_then(|u| u.as_str())
                        .unwrap_or("");
                    let pause_title = if engine.is_paused() {
                        "Rsync: Resume Auto-Sync"
                    } else {
                        "Rsync: Pause Auto-Sync"
                    };
                    json!([
                        {
                            "title": "Rsync: Sync Current File to Remote",
                            "kind": "source",
                            "command": {
                                "title": "Rsync: Sync Current File to Remote",
                                "command": "zed-rsync.syncUpFile",
                                "arguments": [uri]
                            }
                        },
                        {
                            "title": "Rsync: Sync Workspace to Remote",
                            "kind": "source",
                            "command": {
                                "title": "Rsync: Sync Workspace to Remote",
                                "command": "zed-rsync.syncUp"
                            }
                        },
                        {
                            "title": "Rsync: Diff Local to Remote (Dry Run)",
                            "kind": "source",
                            "command": {
                                "title": "Rsync: Diff Local to Remote (Dry Run)",
                                "command": "zed-rsync.diffUp"
                            }
                        },
                        {
                            "title": "Rsync: Sync Remote to Local",
                            "kind": "source",
                            "command": {
                                "title": "Rsync: Sync Remote to Local",
                                "command": "zed-rsync.syncDown"
                            }
                        },
                        {
                            "title": pause_title,
                            "kind": "source",
                            "command": {
                                "title": pause_title,
                                "command": "zed-rsync.togglePause"
                            }
                        }
                    ])
                }
                _ => json!([]),
            };
            let _ = connection
                .sender
                .send(Message::Response(Response::new_ok(req.id.clone(), result)));
        }
        "workspace/executeCommand" => {
            let command = req
                .params
                .get("command")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string();
            let args = req
                .params
                .get("arguments")
                .and_then(|a| a.as_array())
                .cloned()
                .unwrap_or_default();

            let _ = connection.sender.send(Message::Response(Response::new_ok(
                req.id.clone(),
                Value::Null,
            )));

            let eng = Arc::clone(engine);
            let sender = connection.sender.clone();
            thread::spawn(move || match command.as_str() {
                "zed-rsync.syncUp" => {
                    run_and_report(&eng, &sender, SyncScope::Full, Direction::Up, false);
                }
                "zed-rsync.syncDown" => {
                    run_and_report(&eng, &sender, SyncScope::Full, Direction::Down, false);
                }
                "zed-rsync.diffUp" => {
                    run_and_report(&eng, &sender, SyncScope::Full, Direction::Up, true);
                }
                "zed-rsync.syncUpFile" => {
                    if let Some(uri) = args.first().and_then(|v| v.as_str()) {
                        if let Some(path) = uri_to_path(uri) {
                            run_and_report(
                                &eng,
                                &sender,
                                SyncScope::SingleFile(path),
                                Direction::Up,
                                false,
                            );
                        }
                    }
                }
                "zed-rsync.togglePause" => {
                    let next = !eng.is_paused();
                    match eng.set_paused(next) {
                        Ok(()) => {
                            let state = if next { "paused" } else { "resumed" };
                            send_show_message_via_sender(
                                &sender,
                                false,
                                &format!("zed-rsync auto-sync {}", state),
                            );
                        }
                        Err(err) => {
                            send_show_message_via_sender(&sender, true, &err);
                        }
                    }
                }
                _ => {}
            });
        }
        _ => {
            let _ = connection.sender.send(Message::Response(Response::new_err(
                req.id.clone(),
                lsp_server::ErrorCode::MethodNotFound as i32,
                format!("Method not found: {}", req.method),
            )));
        }
    }
}

fn run_and_report(
    engine: &SyncEngine,
    sender: &crossbeam_channel::Sender<Message>,
    scope: SyncScope,
    direction: Direction,
    dry_run: bool,
) {
    if let Err(err) = engine.run_manual_all(scope, direction, dry_run, None) {
        send_show_message_via_sender(sender, true, &err);
    }
}

fn maybe_hot_reload_config(
    workspace_root: &Path,
    overlay: Option<&Value>,
    engine: &Arc<SyncEngine>,
    watcher: &mut Option<ExternalWatcher>,
    connection: &Connection,
    last_fingerprint: &mut ConfigFingerprint,
) {
    let cur = config_fingerprint(workspace_root);
    if cur != *last_fingerprint {
        *last_fingerprint = cur;
        reload_config_and_watcher(workspace_root, overlay, engine, watcher, connection);
    }
}

fn reload_config_and_watcher(
    workspace_root: &Path,
    overlay: Option<&Value>,
    engine: &Arc<SyncEngine>,
    watcher: &mut Option<ExternalWatcher>,
    connection: &Connection,
) {
    *watcher = None;
    match load_config(workspace_root, overlay) {
        Ok(cfg) => {
            engine.update_config(cfg.clone());
            *watcher = start_watcher_if_enabled(cfg.as_ref(), Arc::clone(engine), connection);
            send_log(
                connection,
                false,
                &format!("zed-rsync config reloaded:\n{}", engine.config_summary()),
            );
        }
        Err(err) => {
            send_log(connection, true, &format!("zed-rsync config reload error: {}", err));
            send_show_message(
                connection,
                true,
                &format!("zed-rsync config reload error: {}", err),
            );
        }
    }
}

fn start_watcher_if_enabled(
    cfg: Option<&crate::config::RsyncConfig>,
    engine: Arc<SyncEngine>,
    connection: &Connection,
) -> Option<ExternalWatcher> {
    let cfg = cfg?;
    if !cfg.watch_external {
        return None;
    }
    match ExternalWatcher::start(cfg, engine) {
        Ok(w) => {
            send_log(connection, false, "zed-rsync external watcher started");
            Some(w)
        }
        Err(err) => {
            send_log(connection, true, &format!("zed-rsync watcher failed: {}", err));
            None
        }
    }
}

fn ensure_progress_token(
    sender: &crossbeam_channel::Sender<Message>,
    created: &Arc<Mutex<HashSet<String>>>,
    next_id: &Arc<AtomicI32>,
    token: &str,
) {
    let already = created
        .lock()
        .map(|mut g| !g.insert(token.to_string()))
        .unwrap_or(false);
    if !already {
        let id = RequestId::from(next_id.fetch_add(1, Ordering::Relaxed));
        let _ = sender.send(Message::Request(Request::new(
            id,
            "window/workDoneProgress/create".to_string(),
            json!({ "token": token }),
        )));
    }
}

fn send_log(connection: &Connection, is_error: bool, message: &str) {
    let msg_type = if is_error { 1 } else { 3 };
    let _ = connection.sender.send(Message::Notification(Notification::new(
        "window/logMessage".to_string(),
        json!({ "type": msg_type, "message": message }),
    )));
}

fn send_show_message(connection: &Connection, is_error: bool, message: &str) {
    send_show_message_via_sender(&connection.sender, is_error, message);
}

fn send_show_message_via_sender(
    sender: &crossbeam_channel::Sender<Message>,
    is_error: bool,
    message: &str,
) {
    let msg_type = if is_error { 1 } else { 3 };
    let _ = sender.send(Message::Notification(Notification::new(
        "window/showMessage".to_string(),
        json!({ "type": msg_type, "message": message }),
    )));
}

fn extract_workspace_root(params: &Value) -> Option<PathBuf> {
    if let Some(uri) = params
        .get("workspaceFolders")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|f| f.get("uri"))
        .and_then(|u| u.as_str())
    {
        if let Some(p) = uri_to_path(uri) {
            return Some(p);
        }
    }
    if let Some(uri) = params.get("rootUri").and_then(|u| u.as_str()) {
        if let Some(p) = uri_to_path(uri) {
            return Some(p);
        }
    }
    if let Some(path) = params.get("rootPath").and_then(|p| p.as_str()) {
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    None
}

fn extract_text_doc_path(params: &Value) -> Option<PathBuf> {
    let uri = params
        .get("textDocument")
        .and_then(|td| td.get("uri"))
        .and_then(|u| u.as_str())?;
    uri_to_path(uri)
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let raw = if let Some(rest) = uri.strip_prefix("file://localhost") {
        rest
    } else if let Some(rest) = uri.strip_prefix("file://") {
        rest
    } else {
        return None;
    };
    let decoded = percent_decode_str(raw).decode_utf8_lossy().to_string();
    if decoded.is_empty() {
        None
    } else {
        Some(PathBuf::from(decoded))
    }
}

fn is_config_file(path: &Path, workspace_root: &Path) -> bool {
    let zed_rsync = workspace_root.join(".zed").join("rsync.json");
    let zed_settings = workspace_root.join(".zed").join("settings.json");
    let vscode_settings = workspace_root.join(".vscode").join("settings.json");
    path == zed_rsync || path == zed_settings || path == vscode_settings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_decoding_handles_spaces_and_cjk() {
        let p = uri_to_path("file:///Users/test/my%20project/%E4%B8%AD%E6%96%87.rs").unwrap();
        assert_eq!(p, PathBuf::from("/Users/test/my project/中文.rs"));
    }
}
