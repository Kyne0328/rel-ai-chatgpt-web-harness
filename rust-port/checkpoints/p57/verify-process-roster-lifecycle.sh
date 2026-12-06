#!/usr/bin/env bash
# Standalone tests of the exact P56 projection and the P57 in-memory fold.
set -euo pipefail
if [[ $# -lt 2 || $# -gt 3 ]]; then
    echo "usage: $0 RUSTC_1_95 P56_PROJECTION [P57_LIFECYCLE]" >&2
    exit 2
fi
rustc="$(realpath -- "$1")"
projection="$(realpath -- "$2")"
d="$(cd -- "$(dirname -- "$0")" && pwd)"
lifecycle="$(realpath -- "${3:-$d/../../backend/stage/app-service/src/process_roster_lifecycle.rs}")"
[[ "$("$rustc" --version)" == 'rustc 1.95.0 '* ]]
test "$(sha256sum -- "$projection" | cut -d' ' -f1)" = 6fa8548385bbc019aebec2e060e3e5abe50833af98e6a24ec8308950d94e95d5
test "$(sha256sum -- "$lifecycle" | cut -d' ' -f1)" = b18383d6d71b5e79d38c040318e7096172216abbb5a7a621857ecb3f5747c038
out="$(mktemp -d "${TMPDIR:-/tmp}/relai-p57-fold.XXXXXXXX")"
trap 'rm -rf -- "$out"' EXIT
python3 - "$projection" "$lifecycle" "$out/test.rs" <<'PY'
import json
import pathlib
import sys
proj, life, entry = sys.argv[1:]
pathlib.Path(entry).write_text(f"#[path = {json.dumps(proj, ensure_ascii=False)}]\nmod process_list_projection;\n"
                               f"#[path = {json.dumps(life, ensure_ascii=False)}]\nmod process_roster_lifecycle;\n")
PY
"$rustc" --edition 2024 --test "$out/test.rs" -o "$out/component-tests"
"$out/component-tests" > "$out/output"
test "$(grep -c '^test process_roster_lifecycle::tests::.* \.\.\. ok$' "$out/output")" -eq 6
test "$(grep -c '^test process_list_projection::tests::.* \.\.\. ok$' "$out/output")" -eq 5
grep -q '^test result: ok\. 11 passed; 0 failed;' "$out/output"
cat <<'JSON'
{
  "newLifecycleComponentTests": 6,
  "retainedProjectionComponentTests": 5,
  "ownerProducerImplemented": false,
  "mcpRegistered": false,
  "liveJobsOrStateAccessed": false
}
JSON
