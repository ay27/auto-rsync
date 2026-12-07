mod config;
mod init;
mod lsp;
mod rsync;
mod sync_engine;
mod watcher;
mod wizard;

use clap::{Parser, Subcommand};
use config::load_config;
use rsync::{Direction, ProcessRegistry, SyncResult, SyncScope};
use std::path::PathBuf;
use std::process;
use std::sync::Arc;
use sync_engine::{EventSink, SyncEngine, SyncEvent};

#[derive(Parser)]
#[command(
    name = "auto-rsync-lsp",
    version,
    about = "LSP server and CLI runner for the Auto Rsync Zed extension"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the LSP server over stdio (default when no subcommand is given)
    Lsp,
    /// Sync entire site(s) from local to remote
    Up {
        #[arg(long)]
        site: Option<String>,
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Sync a single file from local to remote
    UpFile {
        file: PathBuf,
        #[arg(long)]
        site: Option<String>,
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Sync entire site(s) from remote to local
    Down {
        #[arg(long)]
        site: Option<String>,
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Sync a single file from remote to local
    DownFile {
        file: PathBuf,
        #[arg(long)]
        site: Option<String>,
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Preview local-to-remote changes (--dry-run --itemize-changes)
    DiffUp {
        #[arg(long)]
        site: Option<String>,
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Preview remote-to-local changes (--dry-run --itemize-changes)
    DiffDown {
        #[arg(long)]
        site: Option<String>,
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Run a standalone external file watcher in the terminal
    Watch {
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Show resolved configuration and pause status
    Status {
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Pause automatic syncing on save for this workspace
    Pause {
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Resume automatic syncing on save for this workspace
    Resume {
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Initialize .zed/rsync.json and .zed/tasks.json in a workspace
    Init {
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
        #[arg(long)]
        from_vscode: bool,
        #[arg(long)]
        force: bool,
    },
    /// Interactive terminal wizard to edit .zed/rsync.json and test connections
    Config {
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
    },
    /// Print or write the JSON Schema for .zed/rsync.json
    Schema {
        #[arg(long)]
        output: Option<PathBuf>,
    },
}

fn main() {
    let cli = Cli::parse();
    let code = match run(cli) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("error: {}", err);
            1
        }
    };
    if code != 0 {
        process::exit(code);
    }
}

fn run(cli: Cli) -> Result<i32, String> {
    match cli.command.unwrap_or(Commands::Lsp) {
        Commands::Lsp => {
            lsp::run_lsp()?;
            Ok(0)
        }
        Commands::Up { site, workspace } => {
            run_cli_sync(&workspace, SyncScope::Full, Direction::Up, false, site.as_deref())
        }
        Commands::UpFile {
            file,
            site,
            workspace,
        } => run_cli_sync(
            &workspace,
            SyncScope::SingleFile(file),
            Direction::Up,
            false,
            site.as_deref(),
        ),
        Commands::Down { site, workspace } => run_cli_sync(
            &workspace,
            SyncScope::Full,
            Direction::Down,
            false,
            site.as_deref(),
        ),
        Commands::DownFile {
            file,
            site,
            workspace,
        } => run_cli_sync(
            &workspace,
            SyncScope::SingleFile(file),
            Direction::Down,
            false,
            site.as_deref(),
        ),
        Commands::DiffUp { site, workspace } => {
            run_cli_sync(&workspace, SyncScope::Full, Direction::Up, true, site.as_deref())
        }
        Commands::DiffDown { site, workspace } => run_cli_sync(
            &workspace,
            SyncScope::Full,
            Direction::Down,
            true,
            site.as_deref(),
        ),
        Commands::Status { workspace } => {
            let root = canonical_workspace(&workspace)?;
            let cfg = load_config(&root, None)?;
            let engine = SyncEngine::new(root, cfg, Arc::new(|_| {}));
            println!("{}", engine.config_summary());
            Ok(0)
        }
        Commands::Pause { workspace } => {
            let root = canonical_workspace(&workspace)?;
            let engine = SyncEngine::new(root, None, Arc::new(|_| {}));
            engine.set_paused(true)?;
            println!("auto-rsync paused.");
            Ok(0)
        }
        Commands::Resume { workspace } => {
            let root = canonical_workspace(&workspace)?;
            let engine = SyncEngine::new(root, None, Arc::new(|_| {}));
            engine.set_paused(false)?;
            println!("auto-rsync resumed.");
            Ok(0)
        }
        Commands::Init {
            workspace,
            from_vscode,
            force,
        } => {
            let root = canonical_workspace(&workspace)?;
            let msgs = init::run_init(&root, from_vscode, force)?;
            for m in msgs {
                println!("{}", m);
            }
            Ok(0)
        }
        Commands::Config { workspace } => {
            let root = canonical_workspace(&workspace)?;
            wizard::run_config_wizard(&root)?;
            Ok(0)
        }
        Commands::Schema { output } => {
            if let Some(out_path) = output {
                if let Some(parent) = out_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("Failed to create parent dir: {}", e))?;
                    }
                }
                std::fs::write(&out_path, init::RSYNC_SCHEMA_JSON)
                    .map_err(|e| format!("Failed to write {}: {}", out_path.display(), e))?;
                println!("Wrote schema to {}", out_path.display());
            } else {
                print!("{}", init::RSYNC_SCHEMA_JSON);
            }
            Ok(0)
        }
        Commands::Watch { workspace } => {
            let root = canonical_workspace(&workspace)?;
            let mut cfg = load_config(&root, None)?
                .ok_or_else(|| "No auto-rsync configuration found in workspace.".to_string())?;
            cfg.watch_external = true;
            let sink: EventSink = Arc::new(|ev| match ev {
                SyncEvent::Log { is_error, message } => {
                    if is_error {
                        eprintln!("{}", message);
                    } else {
                        println!("{}", message);
                    }
                }
                SyncEvent::Notify { is_error, message } if is_error => {
                    eprintln!("{}", message);
                }
                _ => {}
            });
            let engine = Arc::new(SyncEngine::new(root, Some(cfg.clone()), sink));
            let _watcher = watcher::ExternalWatcher::start(&cfg, Arc::clone(&engine))?;
            println!("Watching workspace for external changes (Ctrl-C to stop)...");
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
    }
}

fn canonical_workspace(workspace: &PathBuf) -> Result<PathBuf, String> {
    std::fs::canonicalize(workspace).map_err(|e| {
        format!(
            "Invalid workspace path {}: {}",
            workspace.display(),
            e
        )
    })
}

fn run_cli_sync(
    workspace: &PathBuf,
    scope: SyncScope,
    direction: Direction,
    dry_run: bool,
    site_filter: Option<&str>,
) -> Result<i32, String> {
    let root = canonical_workspace(workspace)?;
    let cfg = load_config(&root, None)?
        .ok_or_else(|| "No auto-rsync configuration found (.zed/rsync.json or .vscode/settings.json).".to_string())?;
    let registry = ProcessRegistry::new();
    let results = sync_engine::run_sync_for_config(
        &cfg,
        &scope,
        direction,
        dry_run,
        site_filter,
        &registry,
        None,
    )?;

    let mut failed = false;
    for res in &results {
        print_result(res);
        if !res.success() {
            failed = true;
        }
    }
    Ok(if failed { 1 } else { 0 })
}

fn print_result(res: &SyncResult) {
    if res.skipped {
        println!(
            "[{}] skipped: {}",
            res.site_name,
            res.skip_reason.as_deref().unwrap_or("unknown")
        );
        return;
    }
    println!(
        "[{}] {} ({}ms, exit={:?})",
        res.site_name,
        if res.dry_run {
            format!("dry-run {}", res.direction.label())
        } else {
            res.direction.label().to_string()
        },
        res.duration_ms,
        res.exit_code
    );
    println!("$ {}", res.command_display);
    if !res.stdout.trim().is_empty() {
        println!("{}", res.stdout.trim_end());
    }
    if !res.stderr.trim().is_empty() {
        eprintln!("{}", res.stderr.trim_end());
    }
}
