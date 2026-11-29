#!/usr/bin/env bash
# Builds release binaries into dist/: the MCP server and the networth service.
set -euo pipefail
cd "$(dirname "$0")/.."

mkdir -p dist
cargo build --release
# The Go module must build with go1.26: sonic (used by SkyHelper-Networth-Go) does not support go1.27.
(
  cd networth
  CGO_ENABLED=0 GOTOOLCHAIN=go1.26.4 go build -trimpath -ldflags="-s -w" -o ../dist/skyblock-networth .
)

# Cargo writes to CARGO_TARGET_DIR when it is set, otherwise to ./target.
target_dir=${CARGO_TARGET_DIR:-target}
cp "$target_dir/release/skyblock-mcp" dist/skyblock-mcp
echo "built dist/skyblock-mcp and dist/skyblock-networth"
