#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "==> Checking Rust wasm32-wasip2 target..."
if ! rustup target list --installed | grep -q '^wasm32-wasip2$'; then
  rustup target add wasm32-wasip2
fi

echo "==> Building Zed Wasm extension..."
(cd "$ROOT_DIR" && cargo build --release --target wasm32-wasip2)

echo "==> Installing auto-rsync-lsp into ~/.cargo/bin..."
(cd "$ROOT_DIR/server" && cargo install --path . --force)

BIN_PATH="$HOME/.cargo/bin/auto-rsync-lsp"
if [[ -x "$BIN_PATH" ]]; then
  echo "==> Installed: $("$BIN_PATH" --version)"
else
  echo "Warning: $BIN_PATH not found after cargo install" >&2
  exit 1
fi

cat <<EOF

Done! Next step in Zed:
1. Open Command Palette (Cmd+Shift+P) -> run "zed: extensions"
2. Click "Install Dev Extension" (top right) and select:
   $ROOT_DIR

Then in any project you want to sync:
  auto-rsync-lsp init --workspace /path/to/your/project
  # or migrate from existing VSCode config:
  auto-rsync-lsp init --from-vscode --workspace /path/to/your/project
EOF
