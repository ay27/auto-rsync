use zed_extension_api::{
    self as zed, serde_json, settings::LspSettings, LanguageServerId, Result, Worktree,
};

struct ZedRsyncExtension;

impl ZedRsyncExtension {
    const BINARY_NAME: &'static str = "zed-rsync-lsp";

    fn resolve_binary(
        language_server_id: &LanguageServerId,
        worktree: &Worktree,
        shell_env: &[(String, String)],
    ) -> Result<(String, Vec<String>, Vec<(String, String)>)> {
        let lsp_settings = LspSettings::for_worktree(language_server_id.as_ref(), worktree).ok();

        let mut env: Vec<(String, String)> = shell_env.to_vec();
        let mut args = vec!["lsp".to_string()];
        let mut command_path: Option<String> = None;

        if let Some(settings) = lsp_settings {
            if let Some(binary) = settings.binary {
                if let Some(path) = binary.path {
                    if !path.is_empty() {
                        command_path = Some(path);
                    }
                }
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

        if command_path.is_none() {
            command_path = worktree.which(Self::BINARY_NAME);
        }

        if command_path.is_none() {
            if let Some((_, home)) = shell_env.iter().find(|(k, _)| k == "HOME") {
                if !home.is_empty() {
                    command_path = Some(format!("{}/.cargo/bin/{}", home.trim_end_matches('/'), Self::BINARY_NAME));
                }
            }
        }

        let command = command_path.ok_or_else(|| {
            format!(
                "Could not find '{}' in PATH or $HOME/.cargo/bin. Install it with scripts/install-local.sh or configure lsp.zed-rsync.binary.path in settings.json.",
                Self::BINARY_NAME
            )
        })?;

        Ok((command, args, env))
    }
}

impl zed::Extension for ZedRsyncExtension {
    fn new() -> Self {
        Self
    }

    fn language_server_command(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &Worktree,
    ) -> Result<zed::Command> {
        let shell_env = worktree.shell_env();
        let (command, args, env) = Self::resolve_binary(language_server_id, worktree, &shell_env)?;

        Ok(zed::Command {
            command,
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

zed::register_extension!(ZedRsyncExtension);
