[English](README.md) | 简体中文

# auto-rsync

对标 VSCode 热门插件 `Sync-Rsync`（`thisboyiscrazy/vscode-rsync`）的 **Zed 编辑器自动 `rsync` 同步插件 + CLI**。

由于 Zed 当前的扩展 API（`zed_extension_api 0.7.0`）尚未开放通用 `onSave` 钩子、自定义侧边栏菜单或独立状态栏灯图标，本插件采用 **`wakatime/zed-wakatime` 同款架构**：

- **Zed Wasm 扩展（仓库根目录，扩展 ID 为 `auto-rsync`）**：向 Zed 注册轻量 LSP（`auto-rsync`），透传工作区 shell 环境（`rsync`、`ssh`、`SSH_AUTH_SOCK`）与 `lsp.auto-rsync.settings`；若本机 `PATH` 中没有 `auto-rsync-lsp`，会自动从 GitHub Releases 下载对应平台二进制。
- **伴生原生二进制 `auto-rsync-lsp`（`server/`）**：
  - **LSP 模式**：监听 Zed 的 `textDocument/didSave`，自动探测配置文件变更热重载（`mtime`），上传时通过底部状态栏 `$/progress` 显示轻量进度提示，**成功时保持静默不弹窗，仅在出错时弹出消息框**。
  - **CLI 与交互式向导模式**：提供 `init`、终端交互式 `config` 向导、全量/单文件 `up` / `down`、`diff-up` / `diff-down` 预览、`pause` / `resume`、`watch`、`status` 和 `schema` 导出。

---

## 核心特性

- **保存即同步**：支持仅同步当前保存文件并保留目录层级（`onSaveIndividual: true`，默认）或整站同步（`onSave: true`），内置站点级防抖合并（`debounceMs: 300`）。
- **安静的状态栏反馈**：同步中在底部栏展示 loading 进度，完成后静默收起，不打断编码；仅当出错时弹窗提醒（如需成功弹窗可手动开启 `notifyOnSuccess: true`）。
- **零门槛兼容 VSCode 配置**：直接读取项目已有 `.vscode/settings.json` 中的 `sync-rsync.*`（支持 JSONC 注释、尾随逗号、`sites`、`flags`、`args`、`deleteFiles`、`exclude`、`include`、`shell`、钩子），也可用 `auto-rsync-lsp init --from-vscode` 一键转换。
- **交互式向导 + JSON Schema 智能提示**：支持在 Zed 终端中运行 `auto-rsync-lsp config`（或 Task `Rsync: Configure`）管理站点、开关选项并一键测试 SSH/rsync 连通性；手写 `.zed/rsync.json` 时也自带字段补全与校验。
- **多站点与安全默认值**：支持多目标站点、`exclude` / `include` 过滤、`delete` 默认关闭、`watchExternal` 默认关闭；**未配置 rsync 的项目保持完全静默**，零后台占用。

---

## 安装方式

### 方式一：Zed 官方扩展市场

在 Zed 扩展页（`Cmd+Shift+P` → `zed: extensions`）搜索 **`Auto Rsync`**（`auto-rsync`）直接安装即可。首次启动会自动从 GitHub Releases 下载对应 macOS / Linux 的 `auto-rsync-lsp` 二进制。

> 若你还希望在终端或 Zed Tasks 里直接调用 `auto-rsync-lsp`（如 `init`、`config`、`status`），可从 [Releases](https://github.com/ay27/auto-rsync/releases) 解压放到 `PATH` 中，或通过下方本地脚本安装。

### 方式二：本机源码构建安装（Dev Extension）

请确认本机已安装 `rustup`、`cargo` 和 `rsync`，然后执行：

```bash
git clone https://github.com/ay27/auto-rsync.git
cd auto-rsync
bash scripts/install-local.sh
```

脚本会自动编译 `wasm32-wasip2` 扩展，并将 `auto-rsync-lsp` 安装到 `~/.cargo/bin/auto-rsync-lsp`。

接着在 Zed 中加载本地开发扩展：
1. 打开命令面板（macOS `Cmd+Shift+P` / Linux `Ctrl+Shift+P`），运行 **`zed: extensions`**。
2. 点击右上角 **Install Dev Extension**，选择刚克隆的 `auto-rsync` 目录。

---

## 配置方式详解

### 1. 配置读取优先级与自动热重载

`auto-rsync` 按以下优先级加载当前工作区配置：

1. **`.zed/rsync.json`**（Zed 原生主配置，优先级最高）
2. **`.vscode/settings.json`**（自动提取 `sync-rsync.*` 字段，支持 JSONC 注释与尾随逗号）
3. **`.zed/settings.json`**（读取 `lsp.auto-rsync.settings`，亦向下兼容 `lsp.sync-rsync.settings` / `lsp.zed-rsync.settings` 作为覆盖项；若前两者不存在且此处配了 `sites` 或 `remotePath` 也可独立生效）

如果上述位置均未配置远端目标，`auto-rsync-lsp` 会保持**完全静默休眠**。

**自动热重载**：无论是在 Zed 内编辑配置文件，还是通过终端向导修改 `.zed/rsync.json`，LSP 都会在下次保存或执行命令前对比文件 `mtime` 与大小，自动热重载最新配置，无需重启 Zed。

### 2. 初始化与交互式配置向导（推荐）

在需要同步的项目根目录运行：

```bash
# 生成带 $schema 智能提示的 .zed/rsync.json 与 .zed/tasks.json
auto-rsync-lsp init

# 如果项目里已有 .vscode/settings.json，可直接迁移转换：
auto-rsync-lsp init --from-vscode

# 打开终端交互式配置向导（推荐）
auto-rsync-lsp config
```

在 Zed 内也可直接按 `Cmd+Shift+P` → `task: spawn` → **`Rsync: Configure`** 在底部终端唤出配置向导，支持：
- 多选切换全局开关（`onSave`、`onSaveIndividual`、`watchExternal`、`notifyOnSuccess`、`codeActions`）
- 增删改多站点、启用/停用站点
- **Test Connection（dry-run rsync）** 直接校验 SSH 鉴权和远端路径是否可达
- 暂停 / 恢复自动同步

### 3. JSON Schema 智能提示

通过 `auto-rsync-lsp init` 生成的 `.zed/rsync.json` 默认带有 `"$schema"`，在 Zed 中打开即可获得字段补全、悬浮说明与错误标红：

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

离线或内网环境可导出本地 Schema，并将 `"$schema"` 指向 `./rsync.schema.json`：

```bash
auto-rsync-lsp schema --output .zed/rsync.schema.json
```

### 4. 直接沿用 `.vscode/settings.json`

如果团队项目里已经有 `.vscode/settings.json`，**无需新增任何 Zed 配置文件**即可直接同步。已兼容的 `sync-rsync.*` 字段包括：
- `sync-rsync.sites`（`name`、`localPath`/`local`、`remotePath`/`remote`、`flags`、`exclude`、`include`、`delete`/`deleteFiles`、`shell`、`executable`、`options`、`args`、`chmod`、`chown`、`preSyncUp`、`postSyncUp`、`preSyncDown`、`postSyncDown`、`enabled`）
- 顶层默认项：`sync-rsync.local`、`sync-rsync.remote`、`sync-rsync.flags`、`sync-rsync.exclude`、`sync-rsync.include`、`sync-rsync.delete`、`sync-rsync.shell`、`sync-rsync.executable`、`sync-rsync.options`、`sync-rsync.args`、`sync-rsync.onSave`、`sync-rsync.onSaveIndividual`、`sync-rsync.watchExternal`、`sync-rsync.debounceMs`

> 注：为避免旧 VSCode 配置迁移后每次保存都在 Zed 弹框打扰，旧字段 `sync-rsync.notification` **不会**映射为弹窗；如需成功提示请显式设置 `"notifyOnSuccess": true`。

### 5. 字段说明与变量展开

`localPath`、`remotePath`、`shell`、`executable`、`logFile` 及各类钩子支持以下变量：
- `${workspaceRoot}` / `${workspaceFolder}`：工作区根目录绝对路径
- `${workspaceFolderBasename}`：工作区目录名
- `${env:VAR}`：环境变量 `VAR`
- 本地路径开头的 `~/`：当前用户主目录

| 字段 | 默认值 | 说明 |
|---|---|---|
| `onSave` | `false` | 保存任意文件时同步整个站点 |
| `onSaveIndividual` | `true` | 保存时仅同步当前文件（`rsync --relative` 保留相对路径） |
| `watchExternal` | `false` | 开启后台文件监听（覆盖 `git checkout`、外部 CLI 或 AI Agent 修改） |
| `debounceMs` | `300` | 连续保存的防抖合并窗口（毫秒） |
| `notifyOnSuccess` | `false` | 同步成功是否弹出通知窗（失败始终弹窗，底部进度条始终运行） |
| `codeActions` | `true` | 是否在 Zed 代码操作菜单（`Cmd+.`）中显示 Rsync 快捷操作 |
| `logFile` | `null` | 可选日志文件路径（如 `.zed/rsync.log`），追加记录每次执行命令与输出 |
| `flags` | `["-avz"]` | rsync 参数（也兼容 `"rlptzv"` 这类不带 `-` 的字符串） |
| `delete` | `false` | 全量同步时是否传 `--delete`（单文件同步永不删远端文件） |
| `options` / `args` | `[]` | 追加传给 rsync 的原始参数，例如 `["--mkpath"]` |
| `shell` | `null` | 传给 `rsync -e` 的传输命令，例如 `"ssh -p 36000"` |
| `preSyncUp` / `postSyncUp` / `preSyncDown` / `postSyncDown` | `null` | 非 dry-run 同步前后执行的 shell 字符串或参数数组 |

---

## Zed Tasks 与常用 CLI 命令

`auto-rsync-lsp init` 会自动在 `.zed/tasks.json` 写入以下任务（`Cmd+Shift+P` → `task: spawn`）：
- `Rsync: Configure` — 打开交互式配置向导
- `Rsync: Up (All)` — 全量上传
- `Rsync: Up (Current File)` — 上传当前文件
- `Rsync: Down (All)` — 全量拉取到本地
- `Rsync: Down (Current File)` — 拉取当前文件
- `Rsync: Diff Up (Dry Run)` — 预览将上传的变更（`--dry-run --itemize-changes`）
- `Rsync: Diff Down (Dry Run)` — 预览将拉取的变更

常用 CLI 子命令：

```bash
auto-rsync-lsp status [--workspace DIR]   # 查看当前生效配置来源、站点与暂停状态
auto-rsync-lsp pause  [--workspace DIR]   # 暂停自动同步（写入 .zed/.rsync-paused）
auto-rsync-lsp resume [--workspace DIR]   # 恢复自动同步
auto-rsync-lsp watch  [--workspace DIR]   # 在当前终端前台运行外部文件监听同步
auto-rsync-lsp schema [--output PATH]     # 输出或保存 JSON Schema
```

---

## 出错排查指南

### 第一步：定位配置、命令与日志

```bash
# 1. 检查当前工作区实际读取到了哪份配置、站点路径是否正确、是否处于暂停态
auto-rsync-lsp status --workspace /path/to/your/project

# 2. 直接跑一次 Dry-Run，打印完整 rsync 命令与报错信息（不改动远端）
auto-rsync-lsp diff-up --workspace /path/to/your/project
```

在 Zed 内查看运行时日志：
- **查看 LSP 日志（含每次执行的完整 `rsync` 命令、stdout、stderr）**：`Cmd+Shift+P` → **`dev: open language server logs`** → 选择 **`auto-rsync`**。
- **查看扩展加载与 Wasm 编译日志**：`Cmd+Shift+P` → **`zed: open log`**。
- **长期落盘日志**：在 `.zed/rsync.json` 中加上 `"logFile": ".zed/rsync.log"`。

### 第二步：常见问题与处理方法

1. **按 `Cmd+S` 没有反应（既没进度提示也没同步）**
   - **确认 LSP 已挂载当前文件类型**：打开 `dev: open language server logs` 看列表里是否有 `auto-rsync`。若你编辑的是冷门后缀文件且不在 [extension.toml](extension.toml) 的 `languages` 列表中，可将对应语言名加入 `extension.toml`，或开启 `"watchExternal": true`。
   - **检查是否被暂停**：运行 `auto-rsync-lsp status`，若显示 `paused: true`，运行 `auto-rsync-lsp resume`（或删除 `.zed/.rsync-paused`）。
   - **检查是否命中了 `exclude`**：命中 `.git`、`node_modules`、`*.log` 等规则的文件会在触发前直接跳过，不会闪烁进度条。
   - **刚升级过 `auto-rsync-lsp` 二进制**：在已打开的 Zed 窗口执行一次 `Cmd+Shift+P` → **`editor: restart language server`**（或重启 Zed），让旧进程切换到新版二进制。

2. **只有首次 `Cmd+S` 有进度提示，或同长度文件连续保存未覆盖远端**
   - 请确保已更新到最新 `auto-rsync-lsp`（重新执行 `scripts/install-local.sh` 并重启 language server）。
   - 另外，`rsync -avz` 默认按「文件大小 + 秒级修改时间」判断是否跳过：若 1 秒内把文件改成完全相同的字节数，标准 rsync 可能会判定未变化。如需严格按内容校验，可在 `flags` 或 `options` 中加入 `"-c"`（`--checksum`）。

3. **找不到 `auto-rsync-lsp`（离线环境或自定义二进制路径）**
   - 扩展依次按 `lsp.auto-rsync.binary.path` → `PATH` 中的 `auto-rsync-lsp` → 自动下载缓存的 GitHub Release 二进制解析。
   - 若处于离线环境或把二进制放在自定义目录（如 `~/.cargo/bin/auto-rsync-lsp`），可在 `.zed/settings.json` 或 `~/.config/zed/settings.json` 显式指定：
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

4. **远端目录不存在导致同步失败（`No such file or directory` / `mkdir failed`）**
   - 可预先在远端创建父目录，或在配置中添加 `"args": ["--mkpath"]`（需客户端与服务端 rsync 版本支持 `--mkpath`）。

5. **SSH 卡住、要求输密码或每次保存很慢**
   - `auto-rsync` 以非交互方式调用 `rsync`，不支持弹窗输入 SSH 密码。请配置免密公钥（`ssh-add`），并用 `ssh -o BatchMode=yes user@host true` 验证免密登录畅通。
   - 若每次保存新建 SSH 连接耗时较长，强烈建议在 `~/.ssh/config` 开启连接复用：
     ```sshconfig
     Host *
       ControlMaster auto
       ControlPath ~/.ssh/cm-%r@%h:%p
       ControlPersist 10m
     ```

6. **macOS 系统自带 `rsync` 与 Homebrew `rsync` 差异**
   - macOS 自带的 `/usr/bin/rsync` 为 openrsync，不支持 `--mkpath` 等较新参数。如果已通过 Homebrew 安装新版 `rsync`（`brew install rsync`），请确保 `/opt/homebrew/bin` 在 shell `PATH` 中，或在配置里指定 `"executable": "/opt/homebrew/bin/rsync"`。
