use crate::config::{expand_vars, is_excluded, normalize_lexical_path, HookCommand, SiteConfig};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

impl Direction {
    pub fn label(self) -> &'static str {
        match self {
            Direction::Up => "up",
            Direction::Down => "down",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncScope {
    Full,
    SingleFile(PathBuf),
}

#[derive(Debug, Clone)]
pub struct SyncResult {
    pub site_name: String,
    pub direction: Direction,
    pub dry_run: bool,
    pub command_display: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u128,
    pub skipped: bool,
    pub skip_reason: Option<String>,
}

impl SyncResult {
    pub fn success(&self) -> bool {
        self.skipped || self.exit_code == Some(0)
    }
}

#[derive(Debug, Default, Clone)]
pub struct ProcessRegistry {
    active_pids: Arc<Mutex<HashMap<String, Vec<u32>>>>,
}

impl ProcessRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn register(&self, site: &str, pid: u32) {
        if let Ok(mut guard) = self.active_pids.lock() {
            guard.entry(site.to_string()).or_default().push(pid);
        }
    }

    fn unregister(&self, site: &str, pid: u32) {
        if let Ok(mut guard) = self.active_pids.lock() {
            if let Some(list) = guard.get_mut(site) {
                list.retain(|&p| p != pid);
                if list.is_empty() {
                    guard.remove(site);
                }
            }
        }
    }

    pub fn kill_all(&self) -> usize {
        let pids: Vec<u32> = if let Ok(guard) = self.active_pids.lock() {
            guard.values().flat_map(|v| v.iter().copied()).collect()
        } else {
            Vec::new()
        };
        Self::terminate_pids(&pids)
    }

    fn terminate_pids(pids: &[u32]) -> usize {
        let mut count = 0;
        for &pid in pids {
            let status = Command::new("kill")
                .arg("-TERM")
                .arg(pid.to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if status.map(|s| s.success()).unwrap_or(false) {
                count += 1;
            }
        }
        count
    }
}

pub struct BuiltRsyncCommand {
    pub executable: String,
    pub cwd: PathBuf,
    pub args: Vec<String>,
    pub display: String,
}

pub enum CommandPlan {
    Run(BuiltRsyncCommand),
    Skip(String),
}

pub fn relative_to_site(file_path: &Path, site_local_path: &Path) -> Option<PathBuf> {
    let abs_file = if file_path.is_absolute() {
        normalize_lexical_path(file_path)
    } else {
        normalize_lexical_path(&site_local_path.join(file_path))
    };
    let abs_site = normalize_lexical_path(site_local_path);
    abs_file.strip_prefix(&abs_site).ok().map(|p| p.to_path_buf())
}

pub fn build_rsync_command(
    site: &SiteConfig,
    scope: &SyncScope,
    direction: Direction,
    dry_run: bool,
) -> Result<CommandPlan, String> {
    if !site.enabled {
        return Ok(CommandPlan::Skip("site is disabled".to_string()));
    }

    let mut args: Vec<String> = Vec::new();
    args.extend(site.flags.iter().cloned());

    if dry_run {
        if !args.iter().any(|a| a == "--dry-run" || a == "-n") {
            args.push("--dry-run".to_string());
        }
        if !args.iter().any(|a| a == "--itemize-changes" || a == "-i") {
            args.push("--itemize-changes".to_string());
        }
    }

    if let Some(shell) = &site.shell {
        let trimmed = shell.trim();
        if !trimmed.is_empty() {
            args.push("-e".to_string());
            args.push(trimmed.to_string());
        }
    }

    if let Some(chmod) = &site.chmod {
        if !chmod.trim().is_empty() {
            args.push(format!("--chmod={}", chmod.trim()));
        }
    }

    if let Some(chown) = &site.chown {
        if !chown.trim().is_empty() {
            args.push(format!("--chown={}", chown.trim()));
        }
    }

    // Apply include before exclude for full syncs (single-file sync checks exclusion directly).
    if matches!(scope, SyncScope::Full) {
        if site.delete {
            args.push("--delete".to_string());
        }
        for inc in &site.include {
            args.push(format!("--include={}", inc));
        }
        for exc in &site.exclude {
            args.push(format!("--exclude={}", exc));
        }
    }

    args.extend(site.options.iter().cloned());

    let cwd = site.local_path.clone();

    match (scope, direction) {
        (SyncScope::Full, Direction::Up) => {
            let src = ensure_trailing_slash(&site.local_path.to_string_lossy());
            let dst = ensure_trailing_slash(&site.remote_path);
            args.push(src);
            args.push(dst);
        }
        (SyncScope::Full, Direction::Down) => {
            if !dry_run {
                fs::create_dir_all(&site.local_path).map_err(|e| {
                    format!(
                        "Failed to create local directory {}: {}",
                        site.local_path.display(),
                        e
                    )
                })?;
            }
            let src = ensure_trailing_slash(&site.remote_path);
            let dst = ensure_trailing_slash(&site.local_path.to_string_lossy());
            args.push(src);
            args.push(dst);
        }
        (SyncScope::SingleFile(file_path), Direction::Up) => {
            let Some(rel) = relative_to_site(file_path, &site.local_path) else {
                return Ok(CommandPlan::Skip(format!(
                    "file {} is outside site localPath {}",
                    file_path.display(),
                    site.local_path.display()
                )));
            };
            if rel.as_os_str().is_empty() {
                return Ok(CommandPlan::Skip("empty relative path".to_string()));
            }
            if is_excluded(&rel, &site.include, &site.exclude) {
                return Ok(CommandPlan::Skip(format!(
                    "file {} matches exclude rule",
                    rel.display()
                )));
            }
            let abs_file = site.local_path.join(&rel);
            if !abs_file.exists() {
                return Ok(CommandPlan::Skip(format!(
                    "local file {} does not exist",
                    abs_file.display()
                )));
            }
            let rel_str = to_forward_slash(&rel);
            args.push("--relative".to_string());
            args.push(rel_str);
            args.push(ensure_trailing_slash(&site.remote_path));
        }
        (SyncScope::SingleFile(file_path), Direction::Down) => {
            let Some(rel) = relative_to_site(file_path, &site.local_path) else {
                return Ok(CommandPlan::Skip(format!(
                    "file {} is outside site localPath {}",
                    file_path.display(),
                    site.local_path.display()
                )));
            };
            if rel.as_os_str().is_empty() {
                return Ok(CommandPlan::Skip("empty relative path".to_string()));
            }
            if is_excluded(&rel, &site.include, &site.exclude) {
                return Ok(CommandPlan::Skip(format!(
                    "file {} matches exclude rule",
                    rel.display()
                )));
            }
            let local_dest = site.local_path.join(&rel);
            if !dry_run {
                if let Some(parent) = local_dest.parent() {
                    fs::create_dir_all(parent).map_err(|e| {
                        format!(
                            "Failed to create parent directory {}: {}",
                            parent.display(),
                            e
                        )
                    })?;
                }
            }
            let rel_str = to_forward_slash(&rel);
            let remote_src = format!(
                "{}/{}",
                site.remote_path.trim_end_matches('/'),
                rel_str
            );
            args.push(remote_src);
            args.push(local_dest.to_string_lossy().to_string());
        }
    }

    let display = format_command_display(&site.executable, &args);
    Ok(CommandPlan::Run(BuiltRsyncCommand {
        executable: site.executable.clone(),
        cwd,
        args,
        display,
    }))
}

pub fn execute_sync(
    site: &SiteConfig,
    scope: &SyncScope,
    direction: Direction,
    dry_run: bool,
    workspace_root: &Path,
    registry: Option<&ProcessRegistry>,
) -> Result<SyncResult, String> {
    let plan = build_rsync_command(site, scope, direction, dry_run)?;
    let cmd = match plan {
        CommandPlan::Skip(reason) => {
            return Ok(SyncResult {
                site_name: site.name.clone(),
                direction,
                dry_run,
                command_display: String::new(),
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: 0,
                skipped: true,
                skip_reason: Some(reason),
            });
        }
        CommandPlan::Run(c) => c,
    };

    execute_planned_command(site, cmd, direction, dry_run, workspace_root, registry)
}

pub fn execute_planned_command(
    site: &SiteConfig,
    cmd: BuiltRsyncCommand,
    direction: Direction,
    dry_run: bool,
    workspace_root: &Path,
    registry: Option<&ProcessRegistry>,
) -> Result<SyncResult, String> {
    let start = Instant::now();

    if !dry_run {
        match direction {
            Direction::Up => {
                if let Some(hook) = &site.pre_sync_up {
                    run_hook("preSyncUp", hook, workspace_root)?;
                }
            }
            Direction::Down => {
                if let Some(hook) = &site.pre_sync_down {
                    run_hook("preSyncDown", hook, workspace_root)?;
                }
            }
        }
    }

    let mut command = Command::new(&cmd.executable);
    command.args(&cmd.args);
    if cmd.cwd.exists() {
        command.current_dir(&cmd.cwd);
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = command.spawn().map_err(|e| {
        format!(
            "Failed to spawn '{}' for site '{}': {}",
            cmd.executable, site.name, e
        )
    })?;

    let pid = child.id();
    if let Some(reg) = registry {
        reg.register(&site.name, pid);
    }

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let out_thread = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(ref mut pipe) = stdout_pipe {
            let _ = pipe.read_to_string(&mut buf);
        }
        buf
    });

    let err_thread = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.read_to_string(&mut buf);
        }
        buf
    });

    let status = child.wait().map_err(|e| {
        if let Some(reg) = registry {
            reg.unregister(&site.name, pid);
        }
        format!("Failed waiting on rsync for '{}': {}", site.name, e)
    })?;

    if let Some(reg) = registry {
        reg.unregister(&site.name, pid);
    }

    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();

    let result = SyncResult {
        site_name: site.name.clone(),
        direction,
        dry_run,
        command_display: cmd.display,
        exit_code: status.code(),
        stdout,
        stderr,
        duration_ms: start.elapsed().as_millis(),
        skipped: false,
        skip_reason: None,
    };

    if !dry_run && result.success() {
        match direction {
            Direction::Up => {
                if let Some(hook) = &site.post_sync_up {
                    run_hook("postSyncUp", hook, workspace_root)?;
                }
            }
            Direction::Down => {
                if let Some(hook) = &site.post_sync_down {
                    run_hook("postSyncDown", hook, workspace_root)?;
                }
            }
        }
    }

    Ok(result)
}

fn run_hook(stage: &str, hook: &HookCommand, workspace_root: &Path) -> Result<(), String> {
    let output = match hook {
        HookCommand::Shell(cmd) => {
            let expanded = expand_vars(cmd, workspace_root);
            Command::new("/bin/sh")
                .arg("-c")
                .arg(&expanded)
                .current_dir(workspace_root)
                .output()
                .map_err(|e| format!("{} hook failed to start: {}", stage, e))?
        }
        HookCommand::Argv(argv) => {
            if argv.is_empty() {
                return Ok(());
            }
            let program = expand_vars(&argv[0], workspace_root);
            let args: Vec<String> = argv[1..]
                .iter()
                .map(|a| expand_vars(a, workspace_root))
                .collect();
            Command::new(program)
                .args(args)
                .current_dir(workspace_root)
                .output()
                .map_err(|e| format!("{} hook failed to start: {}", stage, e))?
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "{} hook exited with {:?}: {}{}",
            stage,
            output.status.code(),
            stderr.trim(),
            if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                ""
            }
        ));
    }
    Ok(())
}

fn ensure_trailing_slash(s: &str) -> String {
    if s.ends_with('/') {
        s.to_string()
    } else {
        format!("{}/", s)
    }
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

fn format_command_display(exe: &str, args: &[String]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(shell_quote(exe));
    for a in args {
        parts.push(shell_quote(a));
    }
    parts.join(" ")
}

fn shell_quote(s: &str) -> String {
    if s.is_empty()
        || s.chars()
            .any(|c| c.is_whitespace() || matches!(c, '\'' | '"' | '$' | '\\' | '*' | '?'))
    {
        format!("'{}'", s.replace('\'', "'\\''"))
    } else {
        s.to_string()
    }
}
