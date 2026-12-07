use crate::config::{
    expand_local_path, expand_vars, load_config, normalize_flags, parse_jsonc_value, SiteConfig,
};
use crate::init::SCHEMA_URL;
use crate::rsync::{execute_sync, Direction, SyncResult, SyncScope};
use crate::sync_engine::pause_marker_path;
use console::style;
use dialoguer::{theme::ColorfulTheme, Confirm, Input, MultiSelect, Select};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditableSite {
    #[serde(default = "default_site_name")]
    pub name: String,
    #[serde(default = "default_local_path")]
    pub local_path: String,
    #[serde(default = "default_remote_path")]
    pub remote_path: String,
    #[serde(default = "default_flags", deserialize_with = "deserialize_flags")]
    pub flags: Vec<String>,
    #[serde(default)]
    pub delete: bool,
    #[serde(default = "default_excludes")]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditableConfig {
    #[serde(rename = "$schema", default = "default_schema_url")]
    pub schema: String,
    #[serde(default)]
    pub on_save: bool,
    #[serde(default = "default_true")]
    pub on_save_individual: bool,
    #[serde(default)]
    pub watch_external: bool,
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
    #[serde(default)]
    pub notify_on_success: bool,
    #[serde(default = "default_true")]
    pub code_actions: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_file: Option<String>,
    #[serde(default)]
    pub sites: Vec<EditableSite>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

fn default_schema_url() -> String {
    SCHEMA_URL.to_string()
}

fn default_site_name() -> String {
    "default".to_string()
}

fn default_local_path() -> String {
    "${workspaceRoot}/".to_string()
}

fn default_remote_path() -> String {
    "user@remote-host:/path/to/remote/".to_string()
}

fn default_flags() -> Vec<String> {
    vec!["-avz".to_string()]
}

fn default_excludes() -> Vec<String> {
    vec![
        ".git".to_string(),
        ".zed".to_string(),
        ".vscode".to_string(),
        "node_modules".to_string(),
        "target".to_string(),
        "*.log".to_string(),
    ]
}

fn default_debounce_ms() -> u64 {
    300
}

fn default_true() -> bool {
    true
}

fn deserialize_flags<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Value::deserialize(deserializer)?;
    let parsed = normalize_flags(&val);
    if parsed.is_empty() {
        Ok(default_flags())
    } else {
        Ok(parsed)
    }
}

impl Default for EditableSite {
    fn default() -> Self {
        Self {
            name: default_site_name(),
            local_path: default_local_path(),
            remote_path: default_remote_path(),
            flags: default_flags(),
            delete: false,
            exclude: default_excludes(),
            include: Vec::new(),
            shell: None,
            enabled: true,
            extra: BTreeMap::new(),
        }
    }
}

impl Default for EditableConfig {
    fn default() -> Self {
        Self {
            schema: default_schema_url(),
            on_save: false,
            on_save_individual: true,
            watch_external: false,
            debounce_ms: default_debounce_ms(),
            notify_on_success: false,
            code_actions: true,
            log_file: None,
            sites: vec![EditableSite::default()],
            extra: BTreeMap::new(),
        }
    }
}

pub fn load_editable_config(workspace_root: &Path) -> Result<EditableConfig, String> {
    let rsync_json = workspace_root.join(".zed").join("rsync.json");
    if rsync_json.exists() {
        let val = parse_jsonc_value(&rsync_json)?;
        let mut cfg: EditableConfig = serde_json::from_value(val)
            .map_err(|e| format!("Failed to parse {}: {}", rsync_json.display(), e))?;
        if cfg.schema.trim().is_empty() {
            cfg.schema = default_schema_url();
        }
        if cfg.sites.is_empty() {
            if let Some(remote) = cfg
                .extra
                .remove("remotePath")
                .or_else(|| cfg.extra.remove("remote"))
                .and_then(|v| v.as_str().map(|s| s.to_string()))
            {
                let local = cfg
                    .extra
                    .remove("localPath")
                    .or_else(|| cfg.extra.remove("local"))
                    .and_then(|v| v.as_str().map(|s| s.to_string()))
                    .unwrap_or_else(default_local_path);
                cfg.sites.push(EditableSite {
                    remote_path: remote,
                    local_path: local,
                    ..EditableSite::default()
                });
            }
        }
        return Ok(cfg);
    }

    if let Some(loaded) = load_config(workspace_root, None)? {
        let sites = loaded
            .sites
            .into_iter()
            .map(|s| EditableSite {
                name: s.name,
                local_path: s.local_path.to_string_lossy().to_string(),
                remote_path: s.remote_path,
                flags: s.flags,
                delete: s.delete,
                exclude: s.exclude,
                include: s.include,
                shell: s.shell,
                enabled: s.enabled,
                extra: BTreeMap::new(),
            })
            .collect();
        return Ok(EditableConfig {
            schema: default_schema_url(),
            on_save: loaded.on_save,
            on_save_individual: loaded.on_save_individual,
            watch_external: loaded.watch_external,
            debounce_ms: loaded.debounce_ms,
            notify_on_success: loaded.notify_on_success,
            code_actions: loaded.code_actions,
            log_file: loaded
                .log_file
                .map(|p| p.to_string_lossy().to_string()),
            sites,
            extra: BTreeMap::new(),
        });
    }

    Ok(EditableConfig::default())
}

pub fn save_editable_config(workspace_root: &Path, cfg: &EditableConfig) -> Result<(), String> {
    let zed_dir = workspace_root.join(".zed");
    fs::create_dir_all(&zed_dir)
        .map_err(|e| format!("Failed to create {}: {}", zed_dir.display(), e))?;
    let path = zed_dir.join("rsync.json");
    let mut to_save = cfg.clone();
    if to_save.schema.trim().is_empty() {
        to_save.schema = default_schema_url();
    }
    let json = serde_json::to_string_pretty(&to_save)
        .map_err(|e| format!("Failed to serialize config: {}", e))?;
    fs::write(&path, format!("{}\n", json))
        .map_err(|e| format!("Failed to write {}: {}", path.display(), e))
}

pub fn test_site_connection(
    workspace_root: &Path,
    site: &EditableSite,
) -> Result<SyncResult, String> {
    let runtime_site = SiteConfig {
        name: site.name.clone(),
        local_path: expand_local_path(&site.local_path, workspace_root),
        remote_path: expand_vars(&site.remote_path, workspace_root),
        flags: if site.flags.is_empty() {
            default_flags()
        } else {
            site.flags.clone()
        },
        exclude: site.exclude.clone(),
        include: site.include.clone(),
        delete: site.delete,
        shell: site.shell.as_deref().map(|s| expand_vars(s, workspace_root)),
        executable: "rsync".to_string(),
        options: Vec::new(),
        chmod: None,
        chown: None,
        pre_sync_up: None,
        post_sync_up: None,
        pre_sync_down: None,
        post_sync_down: None,
        enabled: true,
    };

    execute_sync(
        &runtime_site,
        &SyncScope::Full,
        Direction::Up,
        true,
        workspace_root,
        None,
    )
}

pub fn run_config_wizard(workspace_root: &Path) -> Result<(), String> {
    let theme = ColorfulTheme::default();
    let mut cfg = load_editable_config(workspace_root)?;
    let mut dirty = !workspace_root.join(".zed").join("rsync.json").exists();

    loop {
        let paused = pause_marker_path(workspace_root).exists();
        println!();
        println!(
            "{}  {}",
            style("auto-rsync Config Wizard").bold().cyan(),
            if dirty {
                style("[unsaved changes]").yellow().to_string()
            } else {
                style("[saved]").green().to_string()
            }
        );
        println!(
            "Workspace: {} | Sites: {} | Auto-Sync: {}",
            workspace_root.display(),
            cfg.sites.len(),
            if paused {
                style("PAUSED").yellow().to_string()
            } else {
                style("ACTIVE").green().to_string()
            }
        );
        println!(
            "onSave={}  onSaveIndividual={}  watchExternal={}  notifyOnSuccess={}  debounce={}ms",
            cfg.on_save,
            cfg.on_save_individual,
            cfg.watch_external,
            cfg.notify_on_success,
            cfg.debounce_ms
        );
        println!();

        let pause_label = if paused {
            "Resume Auto-Sync"
        } else {
            "Pause Auto-Sync"
        };
        let items = vec![
            "Global Settings (triggers, debounce, notifications)",
            "Manage Sites (add, edit, delete)",
            "Test Connection (dry-run rsync)",
            pause_label,
            "Save & Exit",
            "Exit without saving",
        ];

        let selection = Select::with_theme(&theme)
            .with_prompt("Select an action")
            .items(&items)
            .default(0)
            .interact_opt()
            .map_err(|e| format!("Interactive prompt failed: {}", e))?;

        match selection {
            Some(0) => {
                if edit_global_settings(&theme, &mut cfg)? {
                    dirty = true;
                }
            }
            Some(1) => {
                if manage_sites(&theme, &mut cfg)? {
                    dirty = true;
                }
            }
            Some(2) => {
                run_connection_test_prompt(&theme, workspace_root, &cfg)?;
            }
            Some(3) => {
                let marker = pause_marker_path(workspace_root);
                if paused {
                    if marker.exists() {
                        fs::remove_file(&marker).map_err(|e| e.to_string())?;
                    }
                    println!("{}", style("Auto-sync resumed.").green());
                } else {
                    if let Some(p) = marker.parent() {
                        fs::create_dir_all(p).map_err(|e| e.to_string())?;
                    }
                    fs::write(&marker, "paused\n").map_err(|e| e.to_string())?;
                    println!("{}", style("Auto-sync paused.").yellow());
                }
            }
            Some(4) => {
                save_editable_config(workspace_root, &cfg)?;
                println!(
                    "{}",
                    style(format!(
                        "Saved {}. LSP will hot-reload automatically on next save.",
                        workspace_root.join(".zed").join("rsync.json").display()
                    ))
                    .green()
                );
                break;
            }
            Some(5) | None => {
                if dirty {
                    let confirm = Confirm::with_theme(&theme)
                        .with_prompt("Discard unsaved changes and exit?")
                        .default(false)
                        .interact()
                        .unwrap_or(true);
                    if !confirm {
                        continue;
                    }
                }
                break;
            }
            _ => {}
        }
    }

    Ok(())
}

fn edit_global_settings(theme: &ColorfulTheme, cfg: &mut EditableConfig) -> Result<bool, String> {
    let mut changed = false;
    let bool_labels = [
        "onSave (sync full site on every save)",
        "onSaveIndividual (sync only the saved file)",
        "watchExternal (watch filesystem changes outside Zed)",
        "notifyOnSuccess (popup toast on success; errors always notify)",
        "codeActions (show Rsync commands in Zed Code Actions)",
    ];
    let defaults = [
        cfg.on_save,
        cfg.on_save_individual,
        cfg.watch_external,
        cfg.notify_on_success,
        cfg.code_actions,
    ];

    let chosen = MultiSelect::with_theme(theme)
        .with_prompt("Toggle global flags (Space to toggle, Enter to confirm)")
        .items(&bool_labels)
        .defaults(&defaults)
        .interact_opt()
        .map_err(|e| e.to_string())?;

    if let Some(indices) = chosen {
        let has = |i: usize| indices.contains(&i);
        if cfg.on_save != has(0)
            || cfg.on_save_individual != has(1)
            || cfg.watch_external != has(2)
            || cfg.notify_on_success != has(3)
            || cfg.code_actions != has(4)
        {
            cfg.on_save = has(0);
            cfg.on_save_individual = has(1);
            cfg.watch_external = has(2);
            cfg.notify_on_success = has(3);
            cfg.code_actions = has(4);
            changed = true;
        }
    }

    let debounce: u64 = Input::with_theme(theme)
        .with_prompt("debounceMs")
        .default(cfg.debounce_ms)
        .interact_text()
        .map_err(|e| e.to_string())?;
    if debounce != cfg.debounce_ms {
        cfg.debounce_ms = debounce;
        changed = true;
    }

    let log_default = cfg.log_file.clone().unwrap_or_default();
    let log_input: String = Input::with_theme(theme)
        .with_prompt("logFile (empty to disable, e.g. .zed/rsync.log)")
        .allow_empty(true)
        .default(log_default)
        .interact_text()
        .map_err(|e| e.to_string())?;
    let next_log = if log_input.trim().is_empty() {
        None
    } else {
        Some(log_input.trim().to_string())
    };
    if next_log != cfg.log_file {
        cfg.log_file = next_log;
        changed = true;
    }

    Ok(changed)
}

fn manage_sites(theme: &ColorfulTheme, cfg: &mut EditableConfig) -> Result<bool, String> {
    let mut changed = false;
    loop {
        let mut choices: Vec<String> = cfg
            .sites
            .iter()
            .map(|s| {
                let status = if s.enabled { "enabled" } else { "disabled" };
                format!("{} [{}] ({} -> {})", s.name, status, s.local_path, s.remote_path)
            })
            .collect();
        let add_idx = choices.len();
        choices.push("+ Add new site".to_string());
        let del_idx = choices.len();
        choices.push("- Delete a site".to_string());
        let back_idx = choices.len();
        choices.push("← Back".to_string());

        let picked = Select::with_theme(theme)
            .with_prompt("Select a site to edit")
            .items(&choices)
            .default(0)
            .interact_opt()
            .map_err(|e| e.to_string())?;

        match picked {
            Some(i) if i < add_idx => {
                if edit_single_site(theme, &mut cfg.sites[i])? {
                    changed = true;
                }
            }
            Some(i) if i == add_idx => {
                let mut new_site = EditableSite {
                    name: format!("site-{}", cfg.sites.len() + 1),
                    ..EditableSite::default()
                };
                edit_single_site(theme, &mut new_site)?;
                cfg.sites.push(new_site);
                changed = true;
            }
            Some(i) if i == del_idx => {
                if cfg.sites.is_empty() {
                    println!("No sites to delete.");
                    continue;
                }
                let names: Vec<&str> = cfg.sites.iter().map(|s| s.name.as_str()).collect();
                if let Some(target) = Select::with_theme(theme)
                    .with_prompt("Pick site to delete")
                    .items(&names)
                    .interact_opt()
                    .map_err(|e| e.to_string())?
                {
                    cfg.sites.remove(target);
                    changed = true;
                }
            }
            Some(i) if i == back_idx => break,
            None => break,
            _ => {}
        }
    }
    Ok(changed)
}

fn edit_single_site(theme: &ColorfulTheme, site: &mut EditableSite) -> Result<bool, String> {
    let old = serde_json::to_string(site).unwrap_or_default();

    site.name = Input::with_theme(theme)
        .with_prompt("Site name")
        .default(site.name.clone())
        .interact_text()
        .map_err(|e| e.to_string())?;

    site.local_path = Input::with_theme(theme)
        .with_prompt("localPath")
        .default(site.local_path.clone())
        .interact_text()
        .map_err(|e| e.to_string())?;

    site.remote_path = Input::with_theme(theme)
        .with_prompt("remotePath (e.g. user@host:/path/)")
        .default(site.remote_path.clone())
        .interact_text()
        .map_err(|e| e.to_string())?;

    let flags_str: String = Input::with_theme(theme)
        .with_prompt("flags (space-separated)")
        .default(site.flags.join(" "))
        .interact_text()
        .map_err(|e| e.to_string())?;
    site.flags = flags_str
        .split_whitespace()
        .map(|s| {
            if s.starts_with('-') {
                s.to_string()
            } else {
                format!("-{}", s)
            }
        })
        .collect();
    if site.flags.is_empty() {
        site.flags = default_flags();
    }

    let shell_str: String = Input::with_theme(theme)
        .with_prompt("shell (empty for default ssh, e.g. ssh -p 2222)")
        .allow_empty(true)
        .default(site.shell.clone().unwrap_or_default())
        .interact_text()
        .map_err(|e| e.to_string())?;
    site.shell = if shell_str.trim().is_empty() {
        None
    } else {
        Some(shell_str.trim().to_string())
    };

    site.delete = Confirm::with_theme(theme)
        .with_prompt("delete remote files not present locally? (careful!)")
        .default(site.delete)
        .interact()
        .map_err(|e| e.to_string())?;

    site.enabled = Confirm::with_theme(theme)
        .with_prompt("enabled?")
        .default(site.enabled)
        .interact()
        .map_err(|e| e.to_string())?;

    let exc_str: String = Input::with_theme(theme)
        .with_prompt("exclude patterns (comma-separated)")
        .allow_empty(true)
        .default(site.exclude.join(", "))
        .interact_text()
        .map_err(|e| e.to_string())?;
    site.exclude = split_csv(&exc_str);

    let inc_str: String = Input::with_theme(theme)
        .with_prompt("include patterns (comma-separated)")
        .allow_empty(true)
        .default(site.include.join(", "))
        .interact_text()
        .map_err(|e| e.to_string())?;
    site.include = split_csv(&inc_str);

    let new_s = serde_json::to_string(site).unwrap_or_default();
    Ok(old != new_s)
}

fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn run_connection_test_prompt(
    theme: &ColorfulTheme,
    workspace_root: &Path,
    cfg: &EditableConfig,
) -> Result<(), String> {
    if cfg.sites.is_empty() {
        println!("No sites configured yet.");
        return Ok(());
    }
    let idx = if cfg.sites.len() == 1 {
        0
    } else {
        let names: Vec<String> = cfg
            .sites
            .iter()
            .map(|s| format!("{} ({})", s.name, s.remote_path))
            .collect();
        match Select::with_theme(theme)
            .with_prompt("Select site to test (dry-run)")
            .items(&names)
            .default(0)
            .interact_opt()
            .map_err(|e| e.to_string())?
        {
            Some(i) => i,
            None => return Ok(()),
        }
    };

    let site = &cfg.sites[idx];
    println!(
        "Testing '{}' -> {} ...",
        site.name,
        expand_vars(&site.remote_path, workspace_root)
    );
    match test_site_connection(workspace_root, site) {
        Ok(res) if res.success() => {
            println!(
                "{} ({}ms)\n$ {}",
                style("Connection OK!").green().bold(),
                res.duration_ms,
                res.command_display
            );
            let preview: Vec<&str> = res.stdout.lines().take(10).collect();
            if !preview.is_empty() {
                println!("Dry-run preview (first {} lines):\n{}", preview.len(), preview.join("\n"));
            }
        }
        Ok(res) => {
            println!(
                "{} (exit={:?})\n$ {}\n{}",
                style("Connection failed").red().bold(),
                res.exit_code,
                res.command_display,
                res.stderr.trim()
            );
        }
        Err(err) => {
            println!("{} {}", style("Error:").red().bold(), err);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn editable_config_round_trip_and_extra_fields() {
        let dir = TempDir::new().unwrap();
        let zed = dir.path().join(".zed");
        fs::create_dir_all(&zed).unwrap();
        fs::write(
            zed.join("rsync.json"),
            r#"{
                "onSave": true,
                "sites": [{
                    "name": "prod",
                    "remotePath": "user@host:/app/",
                    "flags": "-avz",
                    "preSyncUp": "echo pre"
                }]
            }"#,
        )
        .unwrap();

        let mut cfg = load_editable_config(dir.path()).unwrap();
        assert_eq!(cfg.schema, SCHEMA_URL);
        assert!(cfg.on_save);
        assert_eq!(cfg.sites[0].flags, vec!["-avz"]);
        assert_eq!(
            cfg.sites[0].extra.get("preSyncUp").and_then(|v| v.as_str()),
            Some("echo pre")
        );

        cfg.notify_on_success = true;
        save_editable_config(dir.path(), &cfg).unwrap();

        let reloaded = load_editable_config(dir.path()).unwrap();
        assert!(reloaded.notify_on_success);
        assert_eq!(reloaded.schema, SCHEMA_URL);
        assert_eq!(
            reloaded.sites[0].extra.get("preSyncUp").and_then(|v| v.as_str()),
            Some("echo pre")
        );
    }

    #[test]
    fn load_editable_imports_vscode_and_tests_connection() {
        let local = TempDir::new().unwrap();
        let remote = TempDir::new().unwrap();
        fs::create_dir_all(local.path().join(".vscode")).unwrap();
        fs::write(
            local.path().join(".vscode/settings.json"),
            format!(
                r#"{{ "sync-rsync.remote": "{}/", "sync-rsync.flags": "av" }}"#,
                remote.path().display()
            ),
        )
        .unwrap();
        fs::write(local.path().join("hello.txt"), "hi").unwrap();

        let cfg = load_editable_config(local.path()).unwrap();
        assert_eq!(cfg.sites.len(), 1);
        assert_eq!(cfg.sites[0].flags, vec!["-av"]);

        let res = test_site_connection(local.path(), &cfg.sites[0]).unwrap();
        assert!(res.success());
        assert!(!remote.path().join("hello.txt").exists());
    }
}
