use crate::config::{extract_vscode_sync_rsync, parse_jsonc_value, strip_jsonc};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::Path;

pub const RSYNC_SCHEMA_JSON: &str = include_str!("../../schemas/rsync.schema.json");
pub const SCHEMA_URL: &str =
    "https://raw.githubusercontent.com/ay27/auto-rsync/main/schemas/rsync.schema.json";

const DEFAULT_RSYNC_JSON: &str = r#"{
  "$schema": "https://raw.githubusercontent.com/ay27/auto-rsync/main/schemas/rsync.schema.json",
  "onSave": false,
  "onSaveIndividual": true,
  "watchExternal": false,
  "debounceMs": 300,
  "notifyOnSuccess": false,
  "sites": [
    {
      "name": "default",
      "localPath": "${workspaceRoot}/",
      "remotePath": "user@remote-host:/path/to/remote/",
      "flags": ["-avz"],
      "delete": false,
      "exclude": [
        ".git",
        ".zed",
        ".vscode",
        "node_modules",
        "target",
        "*.log"
      ],
      "include": []
    }
  ]
}
"#;

pub fn default_tasks_json_array() -> Vec<Value> {
    vec![
        json!({
            "label": "Rsync: Configure",
            "command": "auto-rsync-lsp",
            "args": ["config", "--workspace", "$ZED_WORKTREE_ROOT"],
            "use_new_terminal": false,
            "allow_concurrent_runs": false,
            "reveal": "always"
        }),
        json!({
            "label": "Rsync: Up (All)",
            "command": "auto-rsync-lsp",
            "args": ["up", "--workspace", "$ZED_WORKTREE_ROOT"],
            "use_new_terminal": false,
            "allow_concurrent_runs": false,
            "reveal": "always"
        }),
        json!({
            "label": "Rsync: Up (Current File)",
            "command": "auto-rsync-lsp",
            "args": ["up-file", "$ZED_FILE", "--workspace", "$ZED_WORKTREE_ROOT"],
            "use_new_terminal": false,
            "allow_concurrent_runs": false,
            "reveal": "no_focus"
        }),
        json!({
            "label": "Rsync: Down (All)",
            "command": "auto-rsync-lsp",
            "args": ["down", "--workspace", "$ZED_WORKTREE_ROOT"],
            "use_new_terminal": false,
            "allow_concurrent_runs": false,
            "reveal": "always"
        }),
        json!({
            "label": "Rsync: Down (Current File)",
            "command": "auto-rsync-lsp",
            "args": ["down-file", "$ZED_FILE", "--workspace", "$ZED_WORKTREE_ROOT"],
            "use_new_terminal": false,
            "allow_concurrent_runs": false,
            "reveal": "always"
        }),
        json!({
            "label": "Rsync: Diff Up (Dry Run)",
            "command": "auto-rsync-lsp",
            "args": ["diff-up", "--workspace", "$ZED_WORKTREE_ROOT"],
            "use_new_terminal": false,
            "allow_concurrent_runs": false,
            "reveal": "always"
        }),
        json!({
            "label": "Rsync: Diff Down (Dry Run)",
            "command": "auto-rsync-lsp",
            "args": ["diff-down", "--workspace", "$ZED_WORKTREE_ROOT"],
            "use_new_terminal": false,
            "allow_concurrent_runs": false,
            "reveal": "always"
        }),
    ]
}

pub fn run_init(workspace: &Path, from_vscode: bool, force: bool) -> Result<Vec<String>, String> {
    let zed_dir = workspace.join(".zed");
    fs::create_dir_all(&zed_dir)
        .map_err(|e| format!("Failed to create {}: {}", zed_dir.display(), e))?;

    let mut messages = Vec::new();

    let rsync_json_path = zed_dir.join("rsync.json");
    if rsync_json_path.exists() && !force {
        messages.push(format!(
            "Skipped {} (already exists; pass --force to overwrite)",
            rsync_json_path.display()
        ));
    } else {
        let content = if from_vscode {
            convert_vscode_settings(workspace)?
                .unwrap_or_else(|| DEFAULT_RSYNC_JSON.to_string())
        } else {
            DEFAULT_RSYNC_JSON.to_string()
        };
        fs::write(&rsync_json_path, content)
            .map_err(|e| format!("Failed to write {}: {}", rsync_json_path.display(), e))?;
        messages.push(format!("Wrote {}", rsync_json_path.display()));
    }

    let tasks_path = zed_dir.join("tasks.json");
    let mut existing_tasks: Vec<Value> = if tasks_path.exists() {
        let raw = fs::read_to_string(&tasks_path)
            .map_err(|e| format!("Failed to read {}: {}", tasks_path.display(), e))?;
        let stripped = strip_jsonc(&raw);
        let parsed: Value = serde_json::from_str(&stripped)
            .map_err(|e| format!("Invalid JSON in {}: {}", tasks_path.display(), e))?;
        parsed
            .as_array()
            .cloned()
            .ok_or_else(|| format!("{} must be a JSON array", tasks_path.display()))?
    } else {
        Vec::new()
    };

    let mut added = 0;
    for task in default_tasks_json_array() {
        let label = task.get("label").and_then(|l| l.as_str()).unwrap_or("");
        if let Some(pos) = existing_tasks
            .iter()
            .position(|t| t.get("label").and_then(|l| l.as_str()) == Some(label))
        {
            if force {
                existing_tasks[pos] = task;
                added += 1;
            }
        } else {
            existing_tasks.push(task);
            added += 1;
        }
    }

    let formatted_tasks = serde_json::to_string_pretty(&existing_tasks)
        .map_err(|e| format!("Failed to serialize tasks.json: {}", e))?;
    fs::write(&tasks_path, format!("{}\n", formatted_tasks))
        .map_err(|e| format!("Failed to write {}: {}", tasks_path.display(), e))?;
    messages.push(format!(
        "Updated {} ({} auto-rsync task(s) added/updated)",
        tasks_path.display(),
        added
    ));

    Ok(messages)
}

fn convert_vscode_settings(workspace: &Path) -> Result<Option<String>, String> {
    let vscode_path = workspace.join(".vscode").join("settings.json");
    if !vscode_path.exists() {
        return Ok(None);
    }
    let val = parse_jsonc_value(&vscode_path)?;
    let extracted = extract_vscode_sync_rsync(&val);
    if extracted.is_empty() {
        return Ok(None);
    }
    let mut out = Map::new();
    out.insert("$schema".to_string(), Value::String(SCHEMA_URL.to_string()));
    for (k, v) in extracted {
        if k == "notification" {
            continue;
        }
        out.insert(k, v);
    }
    out.entry("watchExternal".to_string())
        .or_insert_with(|| Value::Bool(false));
    out.entry("notifyOnSuccess".to_string())
        .or_insert_with(|| Value::Bool(false));
    let pretty = serde_json::to_string_pretty(&Value::Object(out))
        .map_err(|e| format!("Failed to serialize converted config: {}", e))?;
    Ok(Some(format!("{}\n", pretty)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_schema_is_valid_json() {
        let val: Value = serde_json::from_str(RSYNC_SCHEMA_JSON).expect("valid schema json");
        assert!(val.get("properties").and_then(|p| p.get("sites")).is_some());
        assert!(val
            .get("properties")
            .and_then(|p| p.get("notifyOnSuccess"))
            .is_some());
    }
}
