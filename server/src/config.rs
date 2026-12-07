use globset::GlobBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    ZedRsyncJson(PathBuf),
    VscodeSettings(PathBuf),
    ZedLspSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum HookCommand {
    Shell(String),
    Argv(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteConfig {
    pub name: String,
    pub local_path: PathBuf,
    pub remote_path: String,
    pub flags: Vec<String>,
    pub exclude: Vec<String>,
    pub include: Vec<String>,
    pub delete: bool,
    pub shell: Option<String>,
    pub executable: String,
    pub options: Vec<String>,
    pub chmod: Option<String>,
    pub chown: Option<String>,
    pub pre_sync_up: Option<HookCommand>,
    pub post_sync_up: Option<HookCommand>,
    pub pre_sync_down: Option<HookCommand>,
    pub post_sync_down: Option<HookCommand>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RsyncConfig {
    pub source: ConfigSource,
    pub workspace_root: PathBuf,
    pub sites: Vec<SiteConfig>,
    pub on_save: bool,
    pub on_save_individual: bool,
    pub watch_external: bool,
    pub debounce_ms: u64,
    pub notify_on_success: bool,
    pub code_actions: bool,
    pub log_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStamp {
    pub exists: bool,
    pub modified: Option<std::time::SystemTime>,
    pub len: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFingerprint {
    pub zed_rsync: FileStamp,
    pub vscode_settings: FileStamp,
    pub zed_settings: FileStamp,
}

fn file_stamp(path: &Path) -> FileStamp {
    match fs::metadata(path) {
        Ok(meta) => FileStamp {
            exists: true,
            modified: meta.modified().ok(),
            len: meta.len(),
        },
        Err(_) => FileStamp {
            exists: false,
            modified: None,
            len: 0,
        },
    }
}

pub fn config_fingerprint(workspace_root: &Path) -> ConfigFingerprint {
    ConfigFingerprint {
        zed_rsync: file_stamp(&workspace_root.join(".zed").join("rsync.json")),
        vscode_settings: file_stamp(&workspace_root.join(".vscode").join("settings.json")),
        zed_settings: file_stamp(&workspace_root.join(".zed").join("settings.json")),
    }
}

/// Strip `//` line comments, `/* ... */` block comments, and trailing commas outside string literals.
pub fn strip_jsonc(input: &str) -> String {
    let mut no_comments = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut in_string = false;
    let mut escape = false;

    while i < len {
        let c = chars[i];
        if in_string {
            no_comments.push(c);
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if c == '"' {
            in_string = true;
            no_comments.push(c);
            i += 1;
            continue;
        }

        if c == '/' && i + 1 < len && chars[i + 1] == '/' {
            i += 2;
            while i < len && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        if c == '/' && i + 1 < len && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < len && !(chars[i] == '*' && chars[i + 1] == '/') {
                if chars[i] == '\n' {
                    no_comments.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }

        no_comments.push(c);
        i += 1;
    }

    // Second pass: remove trailing commas before `}` or `]` outside strings.
    let mut out = String::with_capacity(no_comments.len());
    let chars2: Vec<char> = no_comments.chars().collect();
    let len2 = chars2.len();
    let mut j = 0;
    in_string = false;
    escape = false;

    while j < len2 {
        let c = chars2[j];
        if in_string {
            out.push(c);
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == '"' {
                in_string = false;
            }
            j += 1;
            continue;
        }

        if c == '"' {
            in_string = true;
            out.push(c);
            j += 1;
            continue;
        }

        if c == ',' {
            let mut k = j + 1;
            while k < len2 && chars2[k].is_whitespace() {
                k += 1;
            }
            if k < len2 && (chars2[k] == '}' || chars2[k] == ']') {
                j += 1;
                continue;
            }
        }

        out.push(c);
        j += 1;
    }

    out
}

pub fn parse_jsonc_value(path: &Path) -> Result<Value, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    let stripped = strip_jsonc(&raw);
    serde_json::from_str(&stripped)
        .map_err(|e| format!("Invalid JSON/JSONC in {}: {}", path.display(), e))
}

pub fn load_config(
    workspace_root: &Path,
    lsp_overlay: Option<&Value>,
) -> Result<Option<RsyncConfig>, String> {
    let zed_rsync_path = workspace_root.join(".zed").join("rsync.json");
    let vscode_settings_path = workspace_root.join(".vscode").join("settings.json");

    let file_zed_settings = read_zed_settings_lsp_overlay(workspace_root)?;
    let effective_overlay = merge_json_objects(file_zed_settings.as_ref(), lsp_overlay);

    let (mut raw_obj, source, from_vscode) = if zed_rsync_path.exists() {
        let val = parse_jsonc_value(&zed_rsync_path)?;
        let obj = val
            .as_object()
            .cloned()
            .ok_or_else(|| format!("{} must be a JSON object", zed_rsync_path.display()))?;
        (obj, ConfigSource::ZedRsyncJson(zed_rsync_path), false)
    } else if vscode_settings_path.exists() {
        let val = parse_jsonc_value(&vscode_settings_path)?;
        let extracted = extract_vscode_sync_rsync(&val);
        if extracted.is_empty() {
            if let Some(overlay_obj) = effective_overlay.as_ref().and_then(|v| v.as_object()) {
                if has_site_or_remote(overlay_obj) {
                    (overlay_obj.clone(), ConfigSource::ZedLspSettings, false)
                } else {
                    return Ok(None);
                }
            } else {
                return Ok(None);
            }
        } else {
            (
                extracted,
                ConfigSource::VscodeSettings(vscode_settings_path),
                true,
            )
        }
    } else if let Some(overlay_obj) = effective_overlay.as_ref().and_then(|v| v.as_object()) {
        if has_site_or_remote(overlay_obj) {
            (overlay_obj.clone(), ConfigSource::ZedLspSettings, false)
        } else {
            return Ok(None);
        }
    } else {
        return Ok(None);
    };

    if !matches!(source, ConfigSource::ZedLspSettings) {
        if let Some(overlay_obj) = effective_overlay.as_ref().and_then(|v| v.as_object()) {
            for (k, v) in overlay_obj {
                raw_obj.insert(k.clone(), v.clone());
            }
        }
    }

    build_config_from_object(workspace_root, &raw_obj, source, from_vscode)
}

fn read_zed_settings_lsp_overlay(workspace_root: &Path) -> Result<Option<Value>, String> {
    let settings_path = workspace_root.join(".zed").join("settings.json");
    if !settings_path.exists() {
        return Ok(None);
    }
    let val = parse_jsonc_value(&settings_path)?;
    let lsp = val.get("lsp");
    let overlay = lsp
        .and_then(|v| {
            v.get("auto-rsync")
                .or_else(|| v.get("sync-rsync"))
                .or_else(|| v.get("zed-rsync"))
        })
        .and_then(|v| v.get("settings"))
        .cloned();
    Ok(overlay)
}

fn merge_json_objects(base: Option<&Value>, top: Option<&Value>) -> Option<Value> {
    match (base, top) {
        (None, None) => None,
        (Some(b), None) => Some(b.clone()),
        (None, Some(t)) => Some(t.clone()),
        (Some(b), Some(t)) => {
            if let (Some(bo), Some(to)) = (b.as_object(), t.as_object()) {
                let mut merged = bo.clone();
                for (k, v) in to {
                    merged.insert(k.clone(), v.clone());
                }
                Some(Value::Object(merged))
            } else {
                Some(t.clone())
            }
        }
    }
}

fn has_site_or_remote(obj: &Map<String, Value>) -> bool {
    obj.get("remote")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || obj
            .get("remotePath")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
        || obj
            .get("sites")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false)
}

pub fn extract_vscode_sync_rsync(val: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(obj) = val.as_object() {
        for (k, v) in obj {
            if let Some(rest) = k.strip_prefix("sync-rsync.") {
                out.insert(rest.to_string(), v.clone());
            }
        }
    }
    out
}

fn build_config_from_object(
    workspace_root: &Path,
    obj: &Map<String, Value>,
    source: ConfigSource,
    from_vscode: bool,
) -> Result<Option<RsyncConfig>, String> {
    let default_local = get_str(obj, &["local", "localPath"])
        .map(|s| expand_local_path(&s, workspace_root))
        .unwrap_or_else(|| workspace_root.to_path_buf());
    let default_remote = get_str(obj, &["remote", "remotePath"]).map(|s| expand_vars(&s, workspace_root));
    let default_flags = obj
        .get("flags")
        .map(normalize_flags)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| vec!["-avz".to_string()]);
    let default_exclude = get_string_vec(obj.get("exclude"));
    let default_include = get_string_vec(obj.get("include"));
    let default_delete = get_bool(obj, &["delete", "deleteFiles"]).unwrap_or(false);
    let default_shell = get_str(obj, &["shell"]).map(|s| expand_vars(&s, workspace_root));
    let default_executable = get_str(obj, &["executable"])
        .map(|s| expand_vars(&s, workspace_root))
        .unwrap_or_else(|| "rsync".to_string());
    let mut default_options = get_options_vec(obj.get("options"));
    default_options.extend(get_options_vec(obj.get("args")));
    let default_chmod = get_str(obj, &["chmod"]);
    let default_chown = get_str(obj, &["chown"]);
    let default_pre_up = parse_hook(obj.get("preSyncUp"));
    let default_post_up = parse_hook(obj.get("postSyncUp"));
    let default_pre_down = parse_hook(obj.get("preSyncDown"));
    let default_post_down = parse_hook(obj.get("postSyncDown"));

    let mut sites = Vec::new();
    if let Some(sites_arr) = obj.get("sites").and_then(|v| v.as_array()) {
        for (idx, item) in sites_arr.iter().enumerate() {
            let Some(site_obj) = item.as_object() else {
                return Err(format!("sites[{}] must be an object", idx));
            };
            let remote_raw = get_str(site_obj, &["remotePath", "remote"])
                .or_else(|| default_remote.clone())
                .unwrap_or_default();
            if remote_raw.trim().is_empty() {
                continue;
            }
            let name = get_str(site_obj, &["name"])
                .unwrap_or_else(|| format!("site-{}", idx + 1));
            let local_path = get_str(site_obj, &["localPath", "local"])
                .map(|s| expand_local_path(&s, workspace_root))
                .unwrap_or_else(|| default_local.clone());
            let remote_path = expand_vars(&remote_raw, workspace_root);
            let flags = site_obj
                .get("flags")
                .map(normalize_flags)
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| default_flags.clone());
            let exclude = if site_obj.contains_key("exclude") {
                get_string_vec(site_obj.get("exclude"))
            } else {
                default_exclude.clone()
            };
            let include = if site_obj.contains_key("include") {
                get_string_vec(site_obj.get("include"))
            } else {
                default_include.clone()
            };
            let delete = get_bool(site_obj, &["delete", "deleteFiles"]).unwrap_or(default_delete);
            let shell = get_str(site_obj, &["shell"])
                .map(|s| expand_vars(&s, workspace_root))
                .or_else(|| default_shell.clone());
            let executable = get_str(site_obj, &["executable"])
                .map(|s| expand_vars(&s, workspace_root))
                .unwrap_or_else(|| default_executable.clone());
            let options = if site_obj.contains_key("options") || site_obj.contains_key("args") {
                let mut opts = get_options_vec(site_obj.get("options"));
                opts.extend(get_options_vec(site_obj.get("args")));
                opts
            } else {
                default_options.clone()
            };
            let chmod = get_str(site_obj, &["chmod"]).or_else(|| default_chmod.clone());
            let chown = get_str(site_obj, &["chown"]).or_else(|| default_chown.clone());
            let pre_sync_up = parse_hook(site_obj.get("preSyncUp")).or_else(|| default_pre_up.clone());
            let post_sync_up =
                parse_hook(site_obj.get("postSyncUp")).or_else(|| default_post_up.clone());
            let pre_sync_down =
                parse_hook(site_obj.get("preSyncDown")).or_else(|| default_pre_down.clone());
            let post_sync_down =
                parse_hook(site_obj.get("postSyncDown")).or_else(|| default_post_down.clone());
            let enabled = get_bool(site_obj, &["enabled"]).unwrap_or(true);

            sites.push(SiteConfig {
                name,
                local_path,
                remote_path,
                flags,
                exclude,
                include,
                delete,
                shell,
                executable,
                options,
                chmod,
                chown,
                pre_sync_up,
                post_sync_up,
                pre_sync_down,
                post_sync_down,
                enabled,
            });
        }
    } else if let Some(remote_path) = default_remote {
        if !remote_path.trim().is_empty() {
            sites.push(SiteConfig {
                name: "default".to_string(),
                local_path: default_local,
                remote_path,
                flags: default_flags,
                exclude: default_exclude,
                include: default_include,
                delete: default_delete,
                shell: default_shell,
                executable: default_executable,
                options: default_options,
                chmod: default_chmod,
                chown: default_chown,
                pre_sync_up: default_pre_up,
                post_sync_up: default_post_up,
                pre_sync_down: default_pre_down,
                post_sync_down: default_post_down,
                enabled: true,
            });
        }
    }

    if sites.is_empty() {
        return Ok(None);
    }

    let on_save_raw = get_bool(obj, &["onSave"]);
    let on_save_individual_raw = get_bool(obj, &["onSaveIndividual"]);
    let (on_save, on_save_individual) = match (on_save_raw, on_save_individual_raw) {
        (None, None) => {
            if from_vscode {
                // VSCode sync-rsync defaults onSave/onSaveIndividual to false unless configured,
                // but if neither is specified on a site config, leave both false only if explicitly desired;
                // defaulting onSaveIndividual=true makes migrated configs work smoothly unless disabled.
                (false, true)
            } else {
                (false, true)
            }
        }
        (Some(os), None) => (os, false),
        (None, Some(osi)) => (false, osi),
        (Some(os), Some(osi)) => (os, osi),
    };

    let watch_external = get_bool(obj, &["watchExternal"]).unwrap_or(false);
    let debounce_ms = obj
        .get("debounceMs")
        .and_then(|v| v.as_u64())
        .unwrap_or(300);
    let notify_on_success = get_bool(obj, &["notifyOnSuccess"]).unwrap_or(false);
    let code_actions = get_bool(obj, &["codeActions"]).unwrap_or(true);
    let log_file = get_str(obj, &["logFile"]).map(|s| expand_local_path(&s, workspace_root));

    Ok(Some(RsyncConfig {
        source,
        workspace_root: workspace_root.to_path_buf(),
        sites,
        on_save,
        on_save_individual,
        watch_external,
        debounce_ms,
        notify_on_success,
        code_actions,
        log_file,
    }))
}

fn get_str(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(|v| v.as_str()) {
            return Some(s.to_string());
        }
    }
    None
}

fn get_bool(obj: &Map<String, Value>, keys: &[&str]) -> Option<bool> {
    for k in keys {
        if let Some(b) = obj.get(*k).and_then(|v| v.as_bool()) {
            return Some(b);
        }
    }
    None
}

fn get_string_vec(val: Option<&Value>) -> Vec<String> {
    match val {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn get_options_vec(val: Option<&Value>) -> Vec<String> {
    match val {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect(),
        Some(Value::String(s)) => s.split_whitespace().map(|t| t.to_string()).collect(),
        _ => Vec::new(),
    }
}

fn parse_hook(val: Option<&Value>) -> Option<HookCommand> {
    match val {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(HookCommand::Shell(s.clone())),
        Some(Value::Array(arr)) => {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(HookCommand::Argv(parts))
            }
        }
        _ => None,
    }
}

pub fn normalize_flags(val: &Value) -> Vec<String> {
    let raw_tokens: Vec<String> = match val {
        Value::String(s) => s.split_whitespace().map(|t| t.to_string()).collect(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .flat_map(|s| s.split_whitespace().map(|t| t.to_string()))
            .collect(),
        _ => Vec::new(),
    };

    raw_tokens
        .into_iter()
        .filter(|t| !t.is_empty())
        .map(|t| {
            if t.starts_with('-') {
                t
            } else {
                format!("-{}", t)
            }
        })
        .collect()
}

pub fn expand_vars(input: &str, workspace_root: &Path) -> String {
    let root_str = workspace_root.to_string_lossy();
    let basename = workspace_root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    let mut out = input
        .replace("${workspaceRoot}", &root_str)
        .replace("${workspaceFolder}", &root_str)
        .replace("${workspaceFolderBasename}", &basename);

    // Expand ${env:VAR}
    while let Some(start) = out.find("${env:") {
        if let Some(rel_end) = out[start + 6..].find('}') {
            let var_name = &out[start + 6..start + 6 + rel_end];
            let replacement = env::var(var_name).unwrap_or_default();
            out.replace_range(start..start + 6 + rel_end + 1, &replacement);
        } else {
            break;
        }
    }

    out
}

pub fn expand_local_path(input: &str, workspace_root: &Path) -> PathBuf {
    let expanded = expand_vars(input, workspace_root);
    let expanded = if expanded == "~" {
        env::var("HOME").unwrap_or_else(|_| expanded.clone())
    } else if let Some(rest) = expanded.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            format!("{}/{}", home.trim_end_matches('/'), rest)
        } else {
            expanded
        }
    } else {
        expanded
    };

    let p = PathBuf::from(&expanded);
    let joined = if p.is_absolute() {
        p
    } else {
        workspace_root.join(p)
    };
    normalize_lexical_path(&joined)
}

pub fn normalize_lexical_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp);
                }
            }
            _ => out.push(comp),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

pub fn is_excluded(rel_path: &Path, include: &[String], exclude: &[String]) -> bool {
    let rel_str = to_forward_slash(rel_path);
    let rel_str = rel_str.trim_start_matches("./").trim_start_matches('/');
    if rel_str.is_empty() {
        return false;
    }

    for inc in include {
        if pattern_matches(inc, rel_str) {
            return false;
        }
    }

    for exc in exclude {
        if pattern_matches(exc, rel_str) {
            return true;
        }
    }

    false
}

fn to_forward_slash(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn pattern_matches(pattern: &str, rel_str: &str) -> bool {
    let pat = pattern
        .trim()
        .trim_start_matches("./")
        .trim_start_matches('/')
        .trim_end_matches('/');
    if pat.is_empty() {
        return false;
    }

    // Direct match or directory prefix match (e.g. ".git" matches ".git/HEAD")
    if rel_str == pat || rel_str.starts_with(&format!("{}/", pat)) {
        return true;
    }

    // Segment match when pattern contains no slash (e.g. "node_modules" or "*.log")
    if !pat.contains('/') {
        for seg in rel_str.split('/') {
            if glob_match(pat, seg) {
                return true;
            }
        }
    }

    // Full relative path glob match and `**/pat` match
    if glob_match(pat, rel_str) {
        return true;
    }
    if !pat.starts_with("**/") && glob_match(&format!("**/{}", pat), rel_str) {
        return true;
    }

    // Also match directory glob prefixes like "dist/*" or "build/**"
    let parts: Vec<&str> = rel_str.split('/').collect();
    for len in 1..parts.len() {
        let prefix = parts[..len].join("/");
        if glob_match(pat, &prefix) {
            return true;
        }
    }

    false
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let Ok(glob) = GlobBuilder::new(pattern).literal_separator(false).build() else {
        return false;
    };
    glob.compile_matcher().is_match(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn strip_jsonc_handles_comments_urls_and_trailing_commas() {
        let raw = r#"{
            // line comment
            "url": "https://example.com/a//b", /* inline block */
            /* multi
               line */
            "arr": [
                "one",
                "two",
            ],
        }"#;
        let cleaned = strip_jsonc(raw);
        let parsed: Value = serde_json::from_str(&cleaned).expect("valid json");
        assert_eq!(parsed["url"], "https://example.com/a//b");
        assert_eq!(parsed["arr"], json!(["one", "two"]));
    }

    #[test]
    fn config_priority_and_empty_workspace() {
        let dir = TempDir::new().unwrap();
        // Empty workspace returns None
        assert!(load_config(dir.path(), None).unwrap().is_none());

        // .vscode/settings.json fallback
        fs::create_dir_all(dir.path().join(".vscode")).unwrap();
        fs::write(
            dir.path().join(".vscode/settings.json"),
            r#"{
                // vscode comment
                "sync-rsync.remote": "dev@box:/srv/app/",
                "sync-rsync.flags": "rlptzv",
                "sync-rsync.delete": true,
                "sync-rsync.exclude": [".git", "node_modules"],
            }"#,
        )
        .unwrap();

        let cfg = load_config(dir.path(), None).unwrap().unwrap();
        assert!(matches!(cfg.source, ConfigSource::VscodeSettings(_)));
        assert_eq!(cfg.sites.len(), 1);
        assert_eq!(cfg.sites[0].remote_path, "dev@box:/srv/app/");
        assert_eq!(cfg.sites[0].flags, vec!["-rlptzv"]);
        assert!(cfg.sites[0].delete);
        assert!(!cfg.watch_external);

        // .zed/rsync.json overrides .vscode/settings.json
        fs::create_dir_all(dir.path().join(".zed")).unwrap();
        fs::write(
            dir.path().join(".zed/rsync.json"),
            r#"{
                "sites": [
                    {
                        "name": "staging",
                        "localPath": "${workspaceRoot}/",
                        "remotePath": "zed@box:/srv/staging/",
                        "exclude": [".git", "*.tmp"]
                    }
                ],
                "onSave": true,
                "onSaveIndividual": false
            }"#,
        )
        .unwrap();

        let cfg2 = load_config(dir.path(), None).unwrap().unwrap();
        assert!(matches!(cfg2.source, ConfigSource::ZedRsyncJson(_)));
        assert_eq!(cfg2.sites[0].name, "staging");
        assert_eq!(cfg2.sites[0].remote_path, "zed@box:/srv/staging/");
        assert!(!cfg2.sites[0].delete);
        assert!(cfg2.on_save);
        assert!(!cfg2.on_save_individual);

        // .zed/settings.json overlay applies on top (supports lsp.auto-rsync plus legacy sync-rsync / zed-rsync)
        fs::write(
            dir.path().join(".zed/settings.json"),
            r#"{
                "lsp": {
                    "auto-rsync": {
                        "settings": {
                            "watchExternal": true,
                            "debounceMs": 500
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let cfg3 = load_config(dir.path(), None).unwrap().unwrap();
        assert!(cfg3.watch_external);
        assert_eq!(cfg3.debounce_ms, 500);

        fs::write(
            dir.path().join(".zed/settings.json"),
            r#"{
                "lsp": {
                    "zed-rsync": {
                        "settings": {
                            "debounceMs": 750
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let cfg4 = load_config(dir.path(), None).unwrap().unwrap();
        assert_eq!(cfg4.debounce_ms, 750);
    }

    #[test]
    fn exclude_and_include_matching() {
        let include = vec!["dist/keep.js".to_string()];
        let exclude = vec![
            ".git".to_string(),
            "node_modules".to_string(),
            "*.log".to_string(),
            "dist".to_string(),
        ];

        assert!(is_excluded(Path::new(".git/HEAD"), &include, &exclude));
        assert!(is_excluded(
            Path::new("web/node_modules/pkg/index.js"),
            &include,
            &exclude
        ));
        assert!(is_excluded(Path::new("logs/app.log"), &include, &exclude));
        assert!(is_excluded(Path::new("dist/bundle.js"), &include, &exclude));
        assert!(!is_excluded(Path::new("dist/keep.js"), &include, &exclude));
        assert!(!is_excluded(Path::new("src/main.rs"), &include, &exclude));
    }

    #[test]
    fn vscode_sync_rsync_args_parsed_into_options() {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join(".vscode")).unwrap();
        fs::write(
            dir.path().join(".vscode/settings.json"),
            r#"{
                "sync-rsync.sites": [
                    {
                        "localPath": "${workspaceRoot}",
                        "remotePath": "root@host:/app"
                    }
                ],
                "sync-rsync.args": ["--mkpath", "--compress-level=6"]
            }"#,
        )
        .unwrap();

        let cfg = load_config(dir.path(), None).unwrap().unwrap();
        assert_eq!(
            cfg.sites[0].options,
            vec!["--mkpath".to_string(), "--compress-level=6".to_string()]
        );
    }
}
