#!/usr/bin/env bash
# Calls a tool on a locally running server: scripts/call.sh bazaar '{"query":"enchanted diamond"}'
set -euo pipefail
cd "$(dirname "$0")/.."
set -a; . ./.env; set +a
name=${1:?tool name or "list" or "init"}
args=${2:-'{}'}
case $name in
  init) body='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"call.sh","version":"0"}}}' ;;
  list) body='{"jsonrpc":"2.0","id":1,"method":"tools/list"}' ;;
  *) body=$(jq -cn --arg n "$name" --argjson a "$args" '{jsonrpc:"2.0",id:1,method:"tools/call",params:{name:$n,arguments:$a}}') ;;
esac
# The URL holds the secret: pass it through curl's config on stdin, not on the command line.
response=$(printf 'url = "http://%s/%s/mcp"\n' "${BIND_ADDR:-127.0.0.1:8787}" "$MCP_SECRET_PATH" |
  curl -sS -K - -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' -d "$body")
if [[ $name == init || $name == list ]]; then jq . <<<"$response"; else jq -r '.result.content[0].text // .' <<<"$response"; fi
