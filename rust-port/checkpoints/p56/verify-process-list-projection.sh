#!/usr/bin/env bash
# Standalone pure-Rust component and isolated tagged comparisons, not an MCP gate.
set -euo pipefail
if [[ $# -lt 5 || $# -gt 6 ]]; then
    echo "usage: $0 RUSTC_1_95 P55_STOCK_RUNNER TAG PREPARED_TAG NODE_26_8_2 [MODULE]" >&2
    exit 2
fi
rustc="$(realpath -- "$1")"; runner="$(realpath -- "$2")"; shift 2
[[ "$("$rustc" --version)" == 'rustc 1.95.0 '* ]]
test "$(sha256sum -- "$runner" | cut -d' ' -f1)" = 4e78aa90d099b8291270557b0309fd64160e00095eab3a712d1348c16c5986d2
test "$(sha256sum -- "$(dirname -- "$runner")/stock-terminal-list.mjs" | cut -d' ' -f1)" = 23da20ba0c304878e25545d224c99ee1a6645f3df53ba864034ae40adb0bdabd
d="$(cd -- "$(dirname -- "$0")" && pwd)"
src="$(realpath -- "${4:-$d/../../backend/stage/app-service/src/process_list_projection.rs}")"
t="$(mktemp -d "${TMPDIR:-/tmp}/relai-p56-list.XXXXXXXX")"
trap 'rm -rf -- "$t"' EXIT
"$rustc" --edition 2024 --test "$src" -o "$t/p56-projection-tests"
"$t/p56-projection-tests" --nocapture > "$t/rust.log"
TMPDIR="$t" bash "$runner" "$1" "$2" "$3" > "$t/stock.json"
python3 - "$t/rust.log" "$t/stock.json" <<'PY'
import json
import pathlib
import re
import sys
lines = pathlib.Path(sys.argv[1]).read_text()
stock = json.loads(pathlib.Path(sys.argv[2]).read_text())
assert re.search(r"test result: ok\. 5 passed; 0 failed;", lines)
assert stock["checks"] == 7
assert stock["inputBytesUnchanged"]
assert not stock["processLaunchAllowed"] and not stock["networkAllowed"]
receipts = re.findall(r"(?m)^SHARED_STOCK_PROJECTION:(\d+):(\d+):([\w,-]+)$", lines)
assert len(receipts) == 1
active, terminal, labels = receipts[0]
assert int(active) == stock["defaultActiveCount"]
assert int(terminal) == stock["terminalCount"]
assert labels.split(",") == stock["terminalOrder"]
print(json.dumps(dict(rustComponentTests=5, isolatedStockChecks=7, commonFactsCompared=3,
    stockScope="terminal synthetic records only", rustScope="immutable synthetic owner/workspace snapshots",
    mcpRegistered=False, ownerProducerImplemented=False, noStockInputMutation=True), indent=2))
PY
