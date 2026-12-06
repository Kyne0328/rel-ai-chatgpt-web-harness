#!/usr/bin/env bash
# Run from an isolated workspace. Prints one JSON evidence object to stdout.
set -euo pipefail
if [[ $# != 3 ]]; then
    echo "usage: $0 TAG_CHECKOUT PREPARED_TAG NODE_26_8_2" >&2
    exit 2
fi
tag="$(realpath -- "$1")"; stock="$(realpath -- "$2")"; node="$(realpath -- "$3")"
test "$(git -C "$tag" rev-parse HEAD)" = d3fe775b8f61d858c6e205fba970bc4a21f43376
test "$("$node" --version)" = v26.8.2
for f in src/tools/actionRegistry.js src/tools/operationDefinitionValues.js src/tools/handlers.js \
         src/processManager.ts src/contracts/processes.ts src/mcp/principal.ts \
         src/tools/connector.js src/statePaths.js src/stateLayout.js src/runtimeLifecycle.js; do
    git -C "$tag" show "HEAD:$f" | cmp - "$stock/$f"
done
d="$(cd -- "$(dirname -- "$0")" && pwd)"
r="$(mktemp -d "${TMPDIR:-/tmp}/relai-list-terminal.XXXXXXXX")"
r="$(realpath -- "$r")"
trap 'rm -rf -- "$r"' EXIT
env -i HOME="$r" TMPDIR="$r" XDG_CONFIG_HOME="$r" REL_AI_MCP_STATE_DIR="$r" \
    REL_AI_MCP_DISABLE_UPDATE_CHECK=1 "$node" --permission --allow-fs-read="$stock" \
    --allow-fs-read="$d/stock-terminal-list.mjs" --allow-fs-read="$r" --allow-fs-write="$r" \
    "$d/stock-terminal-list.mjs" "$stock" "$r"
