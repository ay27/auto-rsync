use std::fs;
use zed_extension_api::{
    self as zed, serde_json, settings::LspSettings, LanguageServerId, Result, Worktree,
};

struct AutoRsyncExtension {
    cached_binary_path: Option<String>,
}

impl AutoRsyncExtension {
    const BINARY_NAME: &'static str = "auto-rsync-lsp";
    const GITHUB_REPO: &'static str = "ay27/auto-rsync";

    fn language_server_binary_path(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &Worktree,
    ) -> Result<String> {
        if let Ok(settings) = LspSettings::for_worktree(language_server_id.as_ref(), worktree) {
            if let Some(binary) = settings.binary {
                if let Some(path) = binary.path {
                    if !path.is_empty() {
                        return Ok(path);
                    }
                }
            }
        }

        if let Some(path) = worktree.which(Self::BINARY_NAME) {
            return Ok(path);
        }

        if let Some(path) = &self.cached_binary_path {
            if fs::metadata(path).map_or(false, |m| m.is_file()) {
                return Ok(path.clone());
            }
        }

        let (os, arch) = zed::current_platform();
        let arch_str = match arch {
            zed::Architecture::Aarch64 => "aarch64",
            zed::Architecture::X8664 => "x86_64",
            zed::Architecture::X86 => {
                return Err("auto-rsync-lsp does not provide prebuilt binaries for 32-bit x86".to_string());
            }
        };
        let os_str = match os {
            zed::Os::Mac => "apple-darwin",
            zed::Os::Linux => "unknown-linux-gnu",
            zed::Os::Windows => {
                return Err("auto-rsync-lsp does not currently support Windows; configure lsp.auto-rsync.binary.path manually if using a custom build".to_string());
            }
        };
        let asset_name = format!("{}-{}-{}.tar.gz", Self::BINARY_NAME, arch_str, os_str);

        zed::set_language_server_installation_status(
            language_server_id,
            &zed::LanguageServerInstallationStatus::CheckingForUpdate,
        );

        let release = match zed::latest_github_release(
            Self::GITHUB_REPO,
            zed::GithubReleaseOptions {
                require_assets: true,
                pre_release: false,
            },
        ) {
            Ok(rel) => rel,
            Err(err) => {
                if let Some(existing) = find_existing_cached_binary() {
                    zed::set_language_server_installation_status(
                        language_server_id,
                        &zed::LanguageServerInstallationStatus::None,
                    );
                    self.cached_binary_path = Some(existing.clone());
                    return Ok(existing);
                }
                let msg = format!(
                    "Failed to fetch {} release from GitHub: {}",
                    Self::GITHUB_REPO,
                    err
                );
                zed::set_language_server_installation_status(
                    language_server_id,
                    &zed::LanguageServerInstallationStatus::Failed(msg.clone()),
                );
                return Err(msg);
            }
        };

        let asset = release
            .assets
            .iter()
            .find(|a| a.name == asset_name)
            .ok_or_else(|| {
                let msg = format!(
                    "No release asset '{}' found in {} ({})",
                    asset_name, Self::GITHUB_REPO, release.version
                );
                zed::set_language_server_installation_status(
                    language_server_id,
                    &zed::LanguageServerInstallationStatus::Failed(msg.clone()),
                );
                msg
            })?;

        let version_dir = format!("{}-{}", Self::BINARY_NAME, release.version);
        let binary_path = format!("{}/{}", version_dir, Self::BINARY_NAME);

        if !fs::metadata(&binary_path).map_or(false, |m| m.is_file()) {
            zed::set_language_server_installation_status(
                language_server_id,
                &zed::LanguageServerInstallationStatus::Downloading,
            );

            if let Err(err) = zed::download_file(
                &asset.download_url,
                &version_dir,
                zed::DownloadedFileType::GzipTar,
            ) {
                let msg = format!("Failed to download {}: {}", asset_name, err);
                zed::set_language_server_installation_status(
                    language_server_id,
                    &zed::LanguageServerInstallationStatus::Failed(msg.clone()),
                );
                return Err(msg);
            }

            if let Err(err) = zed::make_file_executable(&binary_path) {
                let msg = format!("Failed to mark {} executable: {}", binary_path, err);
                zed::set_language_server_installation_status(
                    language_server_id,
                    &zed::LanguageServerInstallationStatus::Failed(msg.clone()),
                );
                return Err(msg);
            }

            cleanup_old_versions(&version_dir);
        }

        zed::set_language_server_installation_status(
            language_server_id,
            &zed::LanguageServerInstallationStatus::None,
        );

        self.cached_binary_path = Some(binary_path.clone());
        Ok(binary_path)
    }
}

fn find_existing_cached_binary() -> Option<String> {
    let entries = fs::read_dir(".").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with("auto-rsync-lsp-") {
            let candidate = format!("{}/{}", name_str, AutoRsyncExtension::BINARY_NAME);
            if fs::metadata(&candidate).map_or(false, |m| m.is_file()) {
                return Some(candidate);
            }
        }
    }
    None
}

fn cleanup_old_versions(keep_dir: &str) {
    if let Ok(entries) = fs::read_dir(".") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("auto-rsync-lsp-") && name_str != keep_dir {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

impl zed::Extension for AutoRsyncExtension {
    fn new() -> Self {
        Self {
            cached_binary_path: None,
        }
    }

    fn language_server_command(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &Worktree,
    ) -> Result<zed::Command> {
        let binary_path = self.language_server_binary_path(language_server_id, worktree)?;
        let shell_env = worktree.shell_env();
        let mut env: Vec<(String, String)> = shell_env;
        let mut args = vec!["lsp".to_string()];

        if let Ok(settings) = LspSettings::for_worktree(language_server_id.as_ref(), worktree) {
            if let Some(binary) = settings.binary {
                if let Some(custom_args) = binary.arguments {
                    if !custom_args.is_empty() {
                        args = custom_args;
                    }
                }
                if let Some(custom_env) = binary.env {
                    for (k, v) in custom_env {
                        if let Some(existing) = env.iter_mut().find(|(ek, _)| ek == &k) {
                            existing.1 = v;
                        } else {
                            env.push((k, v));
                        }
                    }
                }
            }
        }

        Ok(zed::Command {
            command: binary_path,
            args,
            env,
        })
    }

    fn language_server_initialization_options(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &Worktree,
    ) -> Result<Option<serde_json::Value>> {
        let settings = LspSettings::for_worktree(language_server_id.as_ref(), worktree)?;
        Ok(settings.settings)
    }

    fn language_server_workspace_configuration(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &Worktree,
    ) -> Result<Option<serde_json::Value>> {
        let settings = LspSettings::for_worktree(language_server_id.as_ref(), worktree)?;
        Ok(settings.settings)
    }
}

zed::register_extension!(AutoRsyncExtension);
