use crate::config::{ConfigSource, RsyncConfig, SiteConfig};
use crate::rsync::{
    build_rsync_command, execute_planned_command, CommandPlan, Direction, ProcessRegistry,
    SyncResult, SyncScope,
};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum SyncEvent {
    ProgressBegin {
        token: String,
        title: String,
        message: String,
    },
    ProgressEnd {
        token: String,
        message: String,
    },
    Log {
        is_error: bool,
        message: String,
    },
    Notify {
        is_error: bool,
        message: String,
    },
}

pub type EventSink = Arc<dyn Fn(SyncEvent) + Send + Sync>;

#[derive(Debug, Clone)]
enum PendingWork {
    Full,
    Files(HashSet<PathBuf>),
}

impl PendingWork {
    fn merge(&mut self, other: PendingWork) {
        match (self, other) {
            (PendingWork::Full, _) => {}
            (slot @ PendingWork::Files(_), PendingWork::Full) => {
                *slot = PendingWork::Full;
            }
            (PendingWork::Files(existing), PendingWork::Files(new_files)) => {
                existing.extend(new_files);
                // Coalesce huge batches (e.g. git checkout) into a single full sync.
                if existing.len() > 25 {
                    *existing = HashSet::new();
                }
            }
        }
    }
}

enum WorkerMsg {
    Enqueue {
        site_index: usize,
        work: PendingWork,
        notify_on_success: bool,
    },
    UpdateConfig(Option<RsyncConfig>),
    Shutdown,
}

pub struct SyncEngine {
    workspace_root: PathBuf,
    config: Arc<Mutex<Option<RsyncConfig>>>,
    paused: Arc<Mutex<bool>>,
    registry: ProcessRegistry,
    sink: EventSink,
    tx: Sender<WorkerMsg>,
    worker_handle: Option<JoinHandle<()>>,
}

impl SyncEngine {
    pub fn new(workspace_root: PathBuf, initial_config: Option<RsyncConfig>, sink: EventSink) -> Self {
        let config = Arc::new(Mutex::new(initial_config.clone()));
        let paused = Arc::new(Mutex::new(pause_marker_path(&workspace_root).exists()));
        let registry = ProcessRegistry::new();
        let (tx, rx) = mpsc::channel();

        let worker_config = initial_config;
        let worker_paused = Arc::clone(&paused);
        let worker_registry = registry.clone();
        let worker_sink = Arc::clone(&sink);
        let worker_root = workspace_root.clone();

        let worker_handle = thread::spawn(move || {
            run_worker(
                rx,
                worker_root,
                worker_config,
                worker_paused,
                worker_registry,
                worker_sink,
            );
        });

        Self {
            workspace_root,
            config,
            paused,
            registry,
            sink,
            tx,
            worker_handle: Some(worker_handle),
        }
    }

    pub fn update_config(&self, new_config: Option<RsyncConfig>) {
        if let Ok(mut guard) = self.config.lock() {
            *guard = new_config.clone();
        }
        let _ = self.tx.send(WorkerMsg::UpdateConfig(new_config));
    }

    pub fn get_config(&self) -> Option<RsyncConfig> {
        self.config.lock().ok().and_then(|g| g.clone())
    }

    pub fn is_paused(&self) -> bool {
        let mem_paused = self.paused.lock().map(|g| *g).unwrap_or(false);
        mem_paused || pause_marker_path(&self.workspace_root).exists()
    }

    pub fn set_paused(&self, pause: bool) -> Result<(), String> {
        let marker = pause_marker_path(&self.workspace_root);
        if pause {
            if let Some(parent) = marker.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&marker, "paused\n").map_err(|e| e.to_string())?;
        } else if marker.exists() {
            fs::remove_file(&marker).map_err(|e| e.to_string())?;
        }
        if let Ok(mut guard) = self.paused.lock() {
            *guard = pause;
        }
        Ok(())
    }

    pub fn enqueue_save(&self, file_path: &Path) {
        if self.is_paused() {
            return;
        }
        let Some(cfg) = self.get_config() else {
            return;
        };
        if !cfg.on_save && !cfg.on_save_individual {
            return;
        }

        let work = if cfg.on_save {
            PendingWork::Full
        } else {
            let mut set = HashSet::new();
            set.insert(file_path.to_path_buf());
            PendingWork::Files(set)
        };

        for (idx, site) in cfg.sites.iter().enumerate() {
            if !site.enabled {
                continue;
            }
            let _ = self.tx.send(WorkerMsg::Enqueue {
                site_index: idx,
                work: work.clone(),
                notify_on_success: cfg.notify_on_success,
            });
        }
    }

    pub fn enqueue_external_changes(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.is_paused() {
            return;
        }
        let Some(cfg) = self.get_config() else {
            return;
        };
        if !cfg.watch_external {
            return;
        }
        let set: HashSet<PathBuf> = paths.into_iter().collect();
        let work = if set.len() > 25 {
            PendingWork::Full
        } else {
            PendingWork::Files(set)
        };
        for (idx, site) in cfg.sites.iter().enumerate() {
            if !site.enabled {
                continue;
            }
            let _ = self.tx.send(WorkerMsg::Enqueue {
                site_index: idx,
                work: work.clone(),
                notify_on_success: false,
            });
        }
    }

    pub fn run_manual_all(
        &self,
        scope: SyncScope,
        direction: Direction,
        dry_run: bool,
        site_filter: Option<&str>,
    ) -> Result<Vec<SyncResult>, String> {
        let Some(cfg) = self.get_config() else {
            return Err("No auto-rsync configuration found in this workspace.".to_string());
        };
        run_sync_for_config(
            &cfg,
            &scope,
            direction,
            dry_run,
            site_filter,
            &self.registry,
            Some(&self.sink),
        )
    }

    pub fn cancel_all(&self) -> usize {
        self.registry.kill_all()
    }

    pub fn config_summary(&self) -> String {
        match self.get_config() {
            None => "auto-rsync: unconfigured (idle)".to_string(),
            Some(cfg) => {
                let src = match &cfg.source {
                    ConfigSource::ZedRsyncJson(p) => p.display().to_string(),
                    ConfigSource::VscodeSettings(p) => p.display().to_string(),
                    ConfigSource::ZedLspSettings => ".zed/settings.json (lsp.auto-rsync)".to_string(),
                };
                let sites: Vec<String> = cfg
                    .sites
                    .iter()
                    .map(|s| format!("{} ({} -> {})", s.name, s.local_path.display(), s.remote_path))
                    .collect();
                format!(
                    "source: {}\npaused: {}\nonSave: {}, onSaveIndividual: {}, watchExternal: {}\nsites:\n  - {}",
                    src,
                    self.is_paused(),
                    cfg.on_save,
                    cfg.on_save_individual,
                    cfg.watch_external,
                    sites.join("\n  - ")
                )
            }
        }
    }
}

impl Drop for SyncEngine {
    fn drop(&mut self) {
        self.registry.kill_all();
        let _ = self.tx.send(WorkerMsg::Shutdown);
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
    }
}

pub fn pause_marker_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(".zed").join(".rsync-paused")
}

pub fn run_sync_for_config(
    cfg: &RsyncConfig,
    scope: &SyncScope,
    direction: Direction,
    dry_run: bool,
    site_filter: Option<&str>,
    registry: &ProcessRegistry,
    sink: Option<&EventSink>,
) -> Result<Vec<SyncResult>, String> {
    let mut results = Vec::new();
    let mut matched_any = false;

    for site in &cfg.sites {
        if let Some(filter) = site_filter {
            if site.name != filter {
                continue;
            }
        }
        matched_any = true;
        let res = run_single_site(cfg, site, scope, direction, dry_run, registry, sink, false)?;
        results.push(res);
    }

    if let Some(filter) = site_filter {
        if !matched_any {
            return Err(format!("Site '{}' not found in configuration.", filter));
        }
    }

    Ok(results)
}

static NEXT_PROGRESS_SEQ: AtomicU64 = AtomicU64::new(1);

#[allow(clippy::too_many_arguments)]
fn run_single_site(
    cfg: &RsyncConfig,
    site: &SiteConfig,
    scope: &SyncScope,
    direction: Direction,
    dry_run: bool,
    registry: &ProcessRegistry,
    sink: Option<&EventSink>,
    notify_on_success: bool,
) -> Result<SyncResult, String> {
    let plan = build_rsync_command(site, scope, direction, dry_run)?;
    let cmd = match plan {
        CommandPlan::Skip(reason) => {
            if let Some(s) = sink {
                s(SyncEvent::Log {
                    is_error: false,
                    message: format!("[{}] skipped: {}", site.name, reason),
                });
            }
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

    let seq = NEXT_PROGRESS_SEQ.fetch_add(1, Ordering::Relaxed);
    let token = format!("auto-rsync:{}:{}", site.name, seq);
    let arrow = match (dry_run, direction) {
        (true, Direction::Up) => "diff ↑",
        (true, Direction::Down) => "diff ↓",
        (false, Direction::Up) => "↑",
        (false, Direction::Down) => "↓",
    };
    let target = match scope {
        SyncScope::Full => "all".to_string(),
        SyncScope::SingleFile(p) => p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_string()),
    };
    let action = format!("{} {} → {}", arrow, target, site.name);

    if let Some(s) = sink {
        s(SyncEvent::ProgressBegin {
            token: token.clone(),
            title: "auto-rsync".to_string(),
            message: action,
        });
    }

    let exec_res = execute_planned_command(
        site,
        cmd,
        direction,
        dry_run,
        &cfg.workspace_root,
        Some(registry),
    );

    match exec_res {
        Ok(res) => {
            let log_line = format!(
                "[{}] {} ({}ms, exit={:?})\n$ {}\n{}{}",
                site.name,
                if res.success() { "OK" } else { "ERR" },
                res.duration_ms,
                res.exit_code,
                res.command_display,
                if res.stdout.trim().is_empty() {
                    String::new()
                } else {
                    format!("{}\n", res.stdout.trim_end())
                },
                if res.stderr.trim().is_empty() {
                    String::new()
                } else {
                    format!("stderr: {}\n", res.stderr.trim_end())
                }
            );
            append_log_file(cfg.log_file.as_deref(), &log_line);

            if let Some(s) = sink {
                s(SyncEvent::Log {
                    is_error: !res.success(),
                    message: log_line,
                });
                if !res.success() {
                    let summary = if res.stderr.trim().is_empty() {
                        format!("auto-rsync [{}] failed (exit {:?})", site.name, res.exit_code)
                    } else {
                        format!(
                            "auto-rsync [{}] failed: {}",
                            site.name,
                            res.stderr.lines().next().unwrap_or("unknown error")
                        )
                    };
                    s(SyncEvent::Notify {
                        is_error: true,
                        message: summary,
                    });
                } else if notify_on_success {
                    s(SyncEvent::Notify {
                        is_error: false,
                        message: format!(
                            "auto-rsync [{}] synced in {}ms",
                            site.name, res.duration_ms
                        ),
                    });
                }

                let end_msg = if res.success() {
                    format!("✓ {} ({}ms)", site.name, res.duration_ms)
                } else {
                    format!("✗ {} failed", site.name)
                };
                s(SyncEvent::ProgressEnd {
                    token,
                    message: end_msg,
                });
            }
            Ok(res)
        }
        Err(err) => {
            append_log_file(
                cfg.log_file.as_deref(),
                &format!("[{}] ERROR: {}\n", site.name, err),
            );
            if let Some(s) = sink {
                s(SyncEvent::Log {
                    is_error: true,
                    message: format!("[{}] ERROR: {}", site.name, err),
                });
                s(SyncEvent::Notify {
                    is_error: true,
                    message: format!("auto-rsync [{}]: {}", site.name, err),
                });
                s(SyncEvent::ProgressEnd {
                    token,
                    message: format!("✗ {} error", site.name),
                });
            }
            Err(err)
        }
    }
}

fn append_log_file(path: Option<&Path>, text: &str) {
    let Some(p) = path else {
        return;
    };
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
        let _ = f.write_all(text.as_bytes());
    }
}

struct PendingEntry {
    work: PendingWork,
    ready_at: Instant,
    notify_on_success: bool,
}

fn run_worker(
    rx: Receiver<WorkerMsg>,
    workspace_root: PathBuf,
    mut current_config: Option<RsyncConfig>,
    paused: Arc<Mutex<bool>>,
    registry: ProcessRegistry,
    sink: EventSink,
) {
    let mut pending: HashMap<usize, PendingEntry> = HashMap::new();

    loop {
        let timeout = next_wait_duration(&pending);
        let msg = match timeout {
            Some(dur) => match rx.recv_timeout(dur) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            },
        };

        if let Some(m) = msg {
            match m {
                WorkerMsg::Shutdown => break,
                WorkerMsg::UpdateConfig(new_cfg) => {
                    current_config = new_cfg;
                    pending.clear();
                }
                WorkerMsg::Enqueue {
                    site_index,
                    work,
                    notify_on_success,
                } => {
                    let debounce = current_config
                        .as_ref()
                        .map(|c| Duration::from_millis(c.debounce_ms))
                        .unwrap_or_else(|| Duration::from_millis(300));
                    let ready_at = Instant::now() + debounce;
                    pending
                        .entry(site_index)
                        .and_modify(|entry| {
                            entry.work.merge(work.clone());
                            if matches!(&entry.work, PendingWork::Files(s) if s.is_empty()) {
                                entry.work = PendingWork::Full;
                            }
                            entry.ready_at = ready_at;
                            entry.notify_on_success |= notify_on_success;
                        })
                        .or_insert(PendingEntry {
                            work,
                            ready_at,
                            notify_on_success,
                        });
                }
            }
            // Drain any additional immediately queued messages so rapid saves coalesce cleanly.
            while let Ok(extra) = rx.try_recv() {
                match extra {
                    WorkerMsg::Shutdown => return,
                    WorkerMsg::UpdateConfig(new_cfg) => {
                        current_config = new_cfg;
                        pending.clear();
                    }
                    WorkerMsg::Enqueue {
                        site_index,
                        work,
                        notify_on_success,
                    } => {
                        let debounce = current_config
                            .as_ref()
                            .map(|c| Duration::from_millis(c.debounce_ms))
                            .unwrap_or_else(|| Duration::from_millis(300));
                        let ready_at = Instant::now() + debounce;
                        pending
                            .entry(site_index)
                            .and_modify(|entry| {
                                entry.work.merge(work.clone());
                                if matches!(&entry.work, PendingWork::Files(s) if s.is_empty()) {
                                    entry.work = PendingWork::Full;
                                }
                                entry.ready_at = ready_at;
                                entry.notify_on_success |= notify_on_success;
                            })
                            .or_insert(PendingEntry {
                                work,
                                ready_at,
                                notify_on_success,
                            });
                    }
                }
            }
        }

        let now = Instant::now();
        let ready_keys: Vec<usize> = pending
            .iter()
            .filter(|(_, e)| e.ready_at <= now)
            .map(|(&idx, _)| idx)
            .collect();

        if ready_keys.is_empty() {
            continue;
        }

        let is_paused = paused.lock().map(|g| *g).unwrap_or(false)
            || pause_marker_path(&workspace_root).exists();

        for idx in ready_keys {
            let Some(entry) = pending.remove(&idx) else {
                continue;
            };
            if is_paused {
                continue;
            }
            let Some(cfg) = current_config.as_ref() else {
                continue;
            };
            let Some(site) = cfg.sites.get(idx) else {
                continue;
            };

            match entry.work {
                PendingWork::Full => {
                    let _ = run_single_site(
                        cfg,
                        site,
                        &SyncScope::Full,
                        Direction::Up,
                        false,
                        &registry,
                        Some(&sink),
                        entry.notify_on_success,
                    );
                }
                PendingWork::Files(files) => {
                    let mut sorted: Vec<PathBuf> = files.into_iter().collect();
                    sorted.sort();
                    for file in sorted {
                        let _ = run_single_site(
                            cfg,
                            site,
                            &SyncScope::SingleFile(file),
                            Direction::Up,
                            false,
                            &registry,
                            Some(&sink),
                            entry.notify_on_success,
                        );
                    }
                }
            }
        }
    }
}

fn next_wait_duration(pending: &HashMap<usize, PendingEntry>) -> Option<Duration> {
    let earliest = pending.values().map(|e| e.ready_at).min()?;
    let now = Instant::now();
    if earliest <= now {
        Some(Duration::from_millis(0))
    } else {
        Some(earliest - now)
    }
}
