"""Materialize one explicit evidence row per known tagged public binding."""
from collections import Counter
import json
from pathlib import Path
import re
import sys

if len(sys.argv) != 4:
    raise SystemExit("usage: generate-binding-ledger.py P42-LEDGER GROUP-RESULTS REPORT")
inventory, group, output = map(Path, sys.argv[1:])
base = json.loads(inventory.read_text())
service_sha = (group / "SERVICE.sha256").read_text().strip()
if not re.fullmatch(r"[a-f0-9]{64}", service_sha):
    raise SystemExit("Linux service SHA-256 missing or invalid")
prior = "prior_only_scoped_positive"
current = "current_scoped_positive"
extra = {"hover": "crate-visible-hover", "trace": "rust-trace-to-read",
         "architecture": "architecture"}
bindings = base["bindings"]
for action, witness in extra.items():
    rpt = group / (witness + ".json")
    if not rpt.is_file() or rpt.stat().st_size == 0:
        raise SystemExit(f"missing linked evidence: {rpt}")
    row = bindings["relai_inspect"][action]
    row.clear()
    row.update(status=current, witnessGate=witness)
for family, actions in bindings.items():
    for row in actions.values():
        if "witnesses" in row:
            row["witnessesAtP42"] = row.pop("witnesses")
            row["reverification"] = "Retained linked gates in the combined P53 verification"
status = Counter(r["status"] for a in bindings.values() for r in a.values())
assert len(bindings) == 16 and sum(status.values()) == 101
assert status[current] == 13 and status[prior] == 11, status
report = {
    "stockTagCommit": base["stockTagCommit"],
    "linuxServiceSha256": service_sha,
    "inventorySource": "../p43/p42-binding-ledger.json",
    "fullBindingParityClaims": 0,
    "publicFamilies": len(bindings),
    "publicBindings": sum(status.values()),
    "countsByStatus": dict(sorted(status.items())),
    "qualification": "Each affirmative row covers a bounded fixture path, not full action parity. Negative tests and discovery cannot qualify.",
    "bindings": bindings,
}
output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
