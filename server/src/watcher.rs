use crate::config::{is_excluded, RsyncConfig};
use crate::rsync::relative_to_site;
use crate::sync_engine::SyncEngine;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct ExternalWatcher {
    _watcher: RecommendedWatcher,
}

impl ExternalWatcher {
    pub fn start(config: &RsyncConfig, engine: Arc<SyncEngine>) -> Result<Self, String> {
        let cfg_clone = config.clone();
        let workspace_root = config.workspace_root.clone();

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else {
                return;
            };
            match event.kind {
                EventKind::Create(_) | EventKind::Modify(_) => {}
                _ => return,
            }
            let valid_paths: Vec<PathBuf> = event
                .paths
                .into_iter()
                .filter(|p| p.is_file() && should_watch_path(p, &workspace_root, &cfg_clone))
                .collect();

            if !valid_paths.is_empty() {
                engine.enqueue_external_changes(valid_paths);
            }
        })
        .map_err(|e| format!("Failed to create filesystem watcher: {}", e))?;

        let mut watched_roots = Vec::new();
        for site in &config.sites {
            if site.enabled && site.local_path.exists() && !watched_roots.contains(&site.local_path)
            {
                watcher
                    .watch(&site.local_path, RecursiveMode::Recursive)
                    .map_err(|e| {
                        format!("Failed to watch {}: {}", site.local_path.display(), e)
                    })?;
                watched_roots.push(site.local_path.clone());
            }
        }

        Ok(Self { _watcher: watcher })
    }
}

fn should_watch_path(path: &Path, workspace_root: &Path, config: &RsyncConfig) -> bool {
    if let Ok(rel_ws) = path.strip_prefix(workspace_root) {
        let s = rel_ws.to_string_lossy();
        if s.starts_with(".git/")
            || s == ".git"
            || s == ".zed/rsync.log"
            || s == ".zed/.rsync-paused"
        {
            return false;
        }
    }

    if let Some(log_path) = &config.log_file {
        if path == log_path {
            return false;
        }
    }

    // Include path if at least one enabled site covers it and does not exclude it.
    config.sites.iter().any(|site| {
        if !site.enabled {
            return false;
        }
        let Some(rel) = relative_to_site(path, &site.local_path) else {
            return false;
        };
        !is_excluded(&rel, &site.include, &site.exclude)
    })
}
