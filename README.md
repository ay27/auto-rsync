# zed-rsync

对标 VSCode 热门插件 `Sync-Rsync`（`thisboyiscrazy/vscode-rsync`）的 **Zed 编辑器自动 rsync 同步插件 + CLI**。

由于 Zed 当前的 `zed_extension_api (0.7.0)` 暂未开放通用 `onSave` 钩子或侧边栏右键菜单，本插件采用 **`wakatime/zed-wakatime` 同款架构**：
- **Zed Wasm 扩展（根目录）**：向 Zed 注册轻量 LSP，并透传项目环境与配置。
- **伴生原生二进制 `zed-rsync-lsp`（`server/`）**：
  - 在 LSP 模式下监听 Zed 的 `textDocument/didSave`、热重载配置、通过 `$/progress` 在底部状态栏展示同步进度、出错时弹窗提示；
  - 在 CLI 模式下提供全量/单文件 Up/Down、Dry-Run 预览、Pause/Resume、Init 以及可选终端 Watcher，可直接挂载到 `.zed/tasks.json`。

---

## 快速安装（本机）

```bash
bash scripts/install-local.sh
```

然后在 Zed 中加载本地开发扩展：
1. `Cmd+Shift+P` → 运行 `zed: extensions`
2. 点击右上角 **Install Dev Extension**，选择本仓库目录

> 卸载只需在 Zed 扩展页卸载 `Sync Rsync`，无侵入。

---

## 在项目中启用

在需要同步的项目根目录运行：

```bash
# 生成 .zed/rsync.json 和 .zed/tasks.json
zed-rsync-lsp init

# 如果项目里已有 .vscode/settings.json 的 sync-rsync.* 配置，直接迁移：
zed-rsync-lsp init --from-vscode
```

或者直接保留 `.vscode/settings.json` 不动——`zed-rsync` 会自动按以下优先级读取配置：
1. `.zed/rsync.json`
2. `.vscode/settings.json` 中的 `sync-rsync.*`（支持 JSONC 注释与尾随逗号）
3. `.zed/settings.json` 中 `lsp.zed-rsync.settings` 覆盖项

**未配置 rsync 的项目保持完全静默**，零后台占用、不弹窗。

---

## 配置示例（`.zed/rsync.json`）

```jsonc
{
  "onSave": false,             // true: 保存任意文件时同步整个站点
  "onSaveIndividual": true,    // true: 保存时仅同步当前文件（保留目录层级）
  "watchExternal": false,      // true: 开启后台文件系统监听（覆盖 git checkout / AI Agent 改文件）
  "debounceMs": 300,           // 保存防抖合并窗口（毫秒）
  "notification": false,       // true: 自动同步成功也弹提示；失败始终提示
  "logFile": ".zed/rsync.log", // 可选：追加记录每次 rsync 命令与输出
  "sites": [
    {
      "name": "dev-server",
      "localPath": "${workspaceRoot}/",
      "remotePath": "user@remote-host:/data/app/",
      "flags": ["-avz"],
      "delete": false,         // 默认关闭，避免误删远端文件
      "shell": "ssh -p 22",
      "exclude": [".git", ".zed", ".vscode", "node_modules", "target", "*.log"],
      "include": [],
      "preSyncUp": "",
      "postSyncUp": ""
    }
  ]
}
```

### 支持的 VSCode `sync-rsync.*` 兼容字段
`sites`（`name`、`localPath`/`local`、`remotePath`/`remote`、`flags`、`exclude`、`include`、`delete`/`deleteFiles`、`shell`、`executable`、`options`、`chmod`、`chown`、`preSyncUp`、`postSyncUp`、`preSyncDown`、`postSyncDown`、`enabled`）、`onSave`、`onSaveIndividual`、`notification`、`watchExternal`、`debounceMs`。

---

## 手动命令与 Zed Tasks

`zed-rsync-lsp init` 会向 `.zed/tasks.json` 写入常用任务，可通过 `Cmd+Shift+P` → `task: spawn`（或自定义快捷键）调用：
- `Rsync: Up (All)` — 全量上传
- `Rsync: Up (Current File)` — 仅上传当前打开文件
- `Rsync: Down (All)` — 全量拉取到本地
- `Rsync: Down (Current File)` — 仅拉取当前文件
- `Rsync: Diff Up (Dry Run)` — 预览将上传的变更（`--dry-run --itemize-changes`）
- `Rsync: Diff Down (Dry Run)` — 预览将拉取的变更

CLI 也支持：
```bash
zed-rsync-lsp status   # 查看当前生效配置与暂停状态
zed-rsync-lsp pause    # 暂停自动同步（写入 .zed/.rsync-paused）
zed-rsync-lsp resume   # 恢复自动同步
zed-rsync-lsp watch    # 在独立终端启动外部文件监听同步
```

---

## 常见问题排查

- **没有触发保存同步**：打开 `Cmd+Shift+P` → `dev: open language server logs`，选择 `zed-rsync` 查看 LSP 日志与实际执行的 `rsync` 命令；确认当前文件类型已在 `extension.toml` 的 `languages` 列表中，或检查是否被 `exclude` 命中。
- **macOS GUI 启动 Zed 找不到 `zed-rsync-lsp`**：确保已执行 `scripts/install-local.sh`（安装到 `~/.cargo/bin/zed-rsync-lsp`），或在 `.zed/settings.json` 中显式指定：
  ```json
  {
    "lsp": {
      "zed-rsync": {
        "binary": {
          "path": "/Users/<you>/.cargo/bin/zed-rsync-lsp",
          "arguments": ["lsp"]
        }
      }
    }
  }
  ```
- **查看扩展加载日志**：`Cmd+Shift+P` → `zed: open log`。
