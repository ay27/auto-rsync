English | [简体中文](README.zh-CN.md)

# auto-rsync

Automatic `rsync` synchronization for the **Zed** editor, modeled after VSCode's popular `Sync-Rsync` (`thisboyiscrazy/vscode-rsync`) extension.

Because Zed's extension API (`zed_extension_api 0.7.0`) does not yet expose generic `onSave` hooks, custom sidebar menus, or custom status-bar LEDs, `auto-rsync` uses the same architecture as `wakatime/zed-wakatime`:

- **Zed Wasm Extension (repo root, extension ID `auto-rsync`)**: registers a lightweight LSP (`auto-rsync`) and forwards workspace shell environment (`rsync`, `ssh`, `SSH_AUTH_SOCK`) and `lsp.auto-rsync.settings`. Automatically downloads prebuilt `auto-rsync-lsp` binaries from GitHub Releases when not found locally on `PATH`.
- **Native Companion Binary `auto-rsync-lsp` (`server/`)**:
  - **LSP mode**: listens to `textDocument/didSave`, auto-reloads configuration on file changes (`mtime` detection), shows non-intrusive bottom status-bar progress (`$/progress`) during uploads, stays silent on success, and pops up notifications **only on error**.
  - **CLI & Interactive Wizard mode**: provides `init`, interactive terminal `config` wizard, `up` / `down` (full or single file), `diff-up` / `diff-down` dry-run previews, `pause` / `resume`, `watch`, `status`, and `schema` export.

---

## Features

- **Sync on Save**: sync only the saved file preserving directory structure (`onSaveIndividual: true`, default) or the entire site (`onSave: true`), with configurable per-site debouncing (`debounceMs: 300`).
- **Quiet Status-Bar Feedback**: shows a loading indicator in Zed's status bar while syncing and finishes silently; popups appear only when an error occurs (opt-in success toast via `notifyOnSuccess: true`).
- **Zero-Migration VSCode Compatibility**: directly reads existing `.vscode/settings.json` (`sync-rsync.*`, including JSONC comments, trailing commas, `sites`, `flags`, `args`, `deleteFiles`, `exclude`, `include`, `shell`, hooks) or converts it via `auto-rsync-lsp init --from-vscode`.
- **Interactive Config Wizard + JSON Schema**: edit sites, toggle triggers, and test SSH/rsync connectivity inside Zed's terminal (`auto-rsync-lsp config` / task `Rsync: Configure`), with full JSON Schema autocomplete in `.zed/rsync.json`.
- **Multi-Site & Safe Defaults**: supports multiple remote targets, `exclude` / `include` globs, `delete: false` by default, `watchExternal: false` by default, and completely silent idle behavior in unconfigured projects.

---

## Installation

### Option A: Zed Extensions Registry

Search for **`Auto Rsync`** (`auto-rsync`) in Zed Extensions (`Cmd+Shift+P` → `zed: extensions`) and click **Install**. On first activation, the extension automatically downloads the matching `auto-rsync-lsp` binary for macOS/Linux from GitHub Releases.

> If you also want to run `auto-rsync-lsp` directly from your terminal (`init`, `config`, `status`, Zed Tasks), download the archive from [Releases](https://github.com/ay27/auto-rsync/releases) into your `PATH` or install via `cargo install --git https://github.com/ay27/auto-rsync auto-rsync-lsp` (or `scripts/install-local.sh`).

### Option B: Local Dev Extension Build

Make sure `rustup`, `cargo`, and `rsync` are installed on your machine, then run:

```bash
git clone https://github.com/ay27/auto-rsync.git
cd auto-rsync
bash scripts/install-local.sh
```

This builds the `wasm32-wasip2` extension and installs `auto-rsync-lsp` into `~/.cargo/bin/auto-rsync-lsp`.

Next, load the extension in Zed:
1. Open the Command Palette (`Cmd+Shift+P` on macOS / `Ctrl+Shift+P` on Linux) and run **`zed: extensions`**.
2. Click **Install Dev Extension** (top right) and select the cloned `auto-rsync` directory.

---

## Configuration Guide

### 1. Configuration Priority & Hot-Reload

`auto-rsync` resolves workspace configuration in the following order:

1. **`.zed/rsync.json`** (primary Zed-native configuration)
2. **`.vscode/settings.json`** (`sync-rsync.*` keys, parsed as JSONC—comments and trailing commas supported)
3. **`.zed/settings.json`** (`lsp.auto-rsync.settings`, or legacy `lsp.sync-rsync.settings` / `lsp.zed-rsync.settings`, overlaid on top of #1/#2 or used standalone if `sites`/`remotePath` is provided there)

If none of these define a remote target, `auto-rsync-lsp` stays **completely idle** with zero background work or popups.

**Automatic Hot-Reload**: Whenever `.zed/rsync.json`, `.vscode/settings.json`, or `.zed/settings.json` is modified—either in Zed or externally via the terminal wizard—`auto-rsync-lsp` checks file timestamps (`mtime` and size) and reloads the configuration automatically before your next save or command. No Zed restart required.

### 2. Initialize & Edit with the Interactive Wizard (Recommended)

In your project root:

```bash
# Create .zed/rsync.json (with $schema) and .zed/tasks.json
auto-rsync-lsp init

# Or migrate an existing .vscode/settings.json setup:
auto-rsync-lsp init --from-vscode

# Launch the interactive terminal configuration wizard:
auto-rsync-lsp config
```

Inside Zed, you can also press `Cmd+Shift+P` → `task: spawn` → **`Rsync: Configure`** to open the interactive wizard in the bottom terminal:
- Toggle global switches (`onSave`, `onSaveIndividual`, `watchExternal`, `notifyOnSuccess`, `codeActions`)
- Add, edit, enable/disable, or delete sites
- Run **Test Connection (dry-run rsync)** to verify SSH keys and remote paths
- Pause or resume auto-sync

### 3. JSON Schema Autocomplete

Configurations generated by `auto-rsync-lsp init` include `"$schema"` at the top for field autocomplete, hover descriptions, and validation in Zed:

```jsonc
{
  "$schema": "https://raw.githubusercontent.com/ay27/auto-rsync/main/schemas/rsync.schema.json",
  "onSave": false,
  "onSaveIndividual": true,
  "watchExternal": false,
  "debounceMs": 300,
  "notifyOnSuccess": false,
  "logFile": ".zed/rsync.log",
  "sites": [
    {
      "name": "dev-server",
      "localPath": "${workspaceRoot}/",
      "remotePath": "user@remote-host:/data/app/",
      "flags": ["-avz"],
      "args": ["--mkpath"],
      "delete": false,
      "shell": "ssh -p 22",
      "exclude": [".git", ".zed", ".vscode", "node_modules", "target", "*.log"],
      "include": [],
      "enabled": true
    }
  ]
}
```

For offline or intranet environments, export the schema locally and point `"$schema"` to `./rsync.schema.json`:

```bash
auto-rsync-lsp schema --output .zed/rsync.schema.json
```

### 4. Keep Existing `.vscode/settings.json` As-Is

If a project already uses VSCode `Sync-Rsync`, you don't need to create `.zed/rsync.json`. Supported `sync-rsync.*` keys include:
- `sync-rsync.sites` (`name`, `localPath`/`local`, `remotePath`/`remote`, `flags`, `exclude`, `include`, `delete`/`deleteFiles`, `shell`, `executable`, `options`, `args`, `chmod`, `chown`, `preSyncUp`, `postSyncUp`, `preSyncDown`, `postSyncDown`, `enabled`)
- Top-level fallbacks: `sync-rsync.local`, `sync-rsync.remote`, `sync-rsync.flags`, `sync-rsync.exclude`, `sync-rsync.include`, `sync-rsync.delete`, `sync-rsync.shell`, `sync-rsync.executable`, `sync-rsync.options`, `sync-rsync.args`, `sync-rsync.onSave`, `sync-rsync.onSaveIndividual`, `sync-rsync.watchExternal`, `sync-rsync.debounceMs`

> Note: Legacy `sync-rsync.notification` is intentionally **not** mapped to Zed popups so migrated configs remain quiet in Zed. Set `"notifyOnSuccess": true` if you explicitly want success toasts.

### 5. Configuration Reference & Variable Expansion

Supported variables in `localPath`, `remotePath`, `shell`, `executable`, `logFile`, and hooks:
- `${workspaceRoot}` / `${workspaceFolder}`: workspace root path
- `${workspaceFolderBasename}`: workspace folder name
- `${env:VAR}`: environment variable `VAR`
- Leading `~/`: user's home directory (in local paths)

| Field | Default | Description |
|---|---|---|
| `onSave` | `false` | Sync the entire site on every file save |
| `onSaveIndividual` | `true` | Sync only the saved file (`rsync --relative`) |
| `watchExternal` | `false` | Watch filesystem changes outside Zed (e.g. `git checkout`, CLI tools) |
| `debounceMs` | `300` | Debounce window (ms) coalescing rapid consecutive saves |
| `notifyOnSuccess` | `false` | Show popup notification on success (errors always notify) |
| `codeActions` | `true` | Expose manual Rsync commands in Zed Code Actions (`Cmd+.`) |
| `logFile` | `null` | Optional path (e.g. `.zed/rsync.log`) to append rsync commands & output |
| `flags` | `["-avz"]` | Rsync flags (strings like `"rlptzv"` are auto-prefixed with `-`) |
| `delete` | `false` | Pass `--delete` on full syncs (never used in single-file mode) |
| `options` / `args` | `[]` | Extra raw rsync arguments, e.g. `["--mkpath"]` |
| `shell` | `null` | Custom transport passed via `-e`, e.g. `"ssh -p 36000"` |
| `preSyncUp` / `postSyncUp` / `preSyncDown` / `postSyncDown` | `null` | Shell string or argv array executed before/after non-dry-run sync |

---

## Zed Tasks & CLI Commands

`auto-rsync-lsp init` adds the following tasks to `.zed/tasks.json` (`Cmd+Shift+P` → `task: spawn`):
- `Rsync: Configure` — interactive configuration wizard
- `Rsync: Up (All)` — full upload
- `Rsync: Up (Current File)` — single-file upload
- `Rsync: Down (All)` — full download
- `Rsync: Down (Current File)` — single-file download
- `Rsync: Diff Up (Dry Run)` — preview upload changes (`--dry-run --itemize-changes`)
- `Rsync: Diff Down (Dry Run)` — preview download changes

Standalone CLI subcommands:

```bash
auto-rsync-lsp status [--workspace DIR]   # Show active config source, sites, and pause state
auto-rsync-lsp pause  [--workspace DIR]   # Pause auto-sync (writes .zed/.rsync-paused)
auto-rsync-lsp resume [--workspace DIR]   # Resume auto-sync
auto-rsync-lsp watch  [--workspace DIR]   # Run external file watcher in foreground terminal
auto-rsync-lsp schema [--output PATH]     # Print or write JSON Schema
```

---

## Troubleshooting

### Step 1: Inspect Active Config, Dry-Run & Logs

```bash
# 1. Verify which config file and sites are active (and whether auto-sync is paused)
auto-rsync-lsp status --workspace /path/to/your/project

# 2. Preview the exact rsync command and output without modifying remote files
auto-rsync-lsp diff-up --workspace /path/to/your/project
```

Inside Zed:
- **LSP logs (exact `rsync` command, stdout, stderr)**: `Cmd+Shift+P` → **`dev: open language server logs`** → select **`auto-rsync`**.
- **Extension host / Wasm build logs**: `Cmd+Shift+P` → **`zed: open log`**.
- **Persistent file log**: add `"logFile": ".zed/rsync.log"` to `.zed/rsync.json`.

### Step 2: Common Issues & Fixes

1. **Nothing happens on `Cmd+S` (no bottom-bar progress, no sync)**
   - **Check if `auto-rsync` LSP started for this file**: Open `dev: open language server logs` and verify `auto-rsync` appears. If you saved a file with an uncommon extension not listed in [extension.toml](extension.toml), either add its Zed language name to `extension.toml` or enable `"watchExternal": true`.
   - **Check pause state**: Run `auto-rsync-lsp status`. If `paused: true`, run `auto-rsync-lsp resume` (or delete `.zed/.rsync-paused`).
   - **Check exclude patterns**: Files matching `exclude` (such as `.git`, `node_modules`, `*.log`) are skipped silently before starting progress.
   - **After updating `auto-rsync-lsp`**: Run `Cmd+Shift+P` → **`editor: restart language server`** (or restart Zed) so existing windows switch to the new binary.

2. **Only the first `Cmd+S` seemed to work, or subsequent identical-size saves didn't overwrite remote**
   - Make sure you are running the latest `auto-rsync-lsp` (`scripts/install-local.sh`) and restarted the language server in Zed (earlier versions reused a single progress token).
   - Note that standard `rsync -avz` skips files if both **file size** and **modification timestamp (1-second resolution)** match the remote copy. If you want checksum-based comparison, add `"--checksum"` (`-c`) to `flags` or `options`.

3. **Zed cannot find `auto-rsync-lsp` (offline or custom binary path)**
   - The extension resolves `lsp.auto-rsync.binary.path` → `auto-rsync-lsp` on `PATH` → cached/auto-downloaded GitHub Release binary.
   - If you run offline or put the binary in a custom location (such as `~/.cargo/bin/auto-rsync-lsp`), set it explicitly in `.zed/settings.json` (or `~/.config/zed/settings.json`):
     ```json
     {
       "lsp": {
         "auto-rsync": {
           "binary": {
             "path": "/absolute/path/to/auto-rsync-lsp",
             "arguments": ["lsp"]
           }
         }
       }
     }
     ```

4. **Rsync fails with `mkdir ... failed` or `No such file or directory` on remote**
   - Ensure the remote parent directory exists, or add `"args": ["--mkpath"]` (requires rsync ≥ 3.2.3 on client/server, or pre-create the remote base path via SSH).

5. **SSH hangs, prompts for password, or is slow on every save**
   - `auto-rsync` runs `rsync` non-interactively and does **not** store passwords or answer interactive prompts. Configure SSH key auth (`ssh-add`) and test non-interactive login with `ssh -o BatchMode=yes user@host true`.
   - To eliminate SSH handshake latency on frequent saves, enable SSH connection multiplexing in `~/.ssh/config`:
     ```sshconfig
     Host *
       ControlMaster auto
       ControlPath ~/.ssh/cm-%r@%h:%p
       ControlPersist 10m
     ```

6. **`rsync` version differences on macOS (`openrsync` vs Homebrew `rsync`)**
   - macOS ships `/usr/bin/rsync` (openrsync), which lacks newer GNU flags such as `--mkpath`. If you installed Homebrew rsync (`brew install rsync`), make sure `/opt/homebrew/bin` is in your shell `PATH` or set `"executable": "/opt/homebrew/bin/rsync"`.
