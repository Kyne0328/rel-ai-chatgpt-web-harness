"""Re-pin existing bounded action evidence to the fully verified P65 build."""
from collections import Counter
import json
from pathlib import Path
import sys

source, results, output = map(Path, sys.argv[1:])
base = json.loads(source.read_text())
run = json.loads((results / "verification.json").read_text())
pin = (results / "SERVICE.sha256").read_text().strip()
assert run["requiredAndPassed"] >= 186 and run["linuxServiceSha256"] == pin
rows = [r for bindings in base["bindings"].values() for r in bindings.values()]
counts = Counter(r["status"] for r in rows)
assert len(rows) == 101 and counts == {
    "current_scoped_positive": 14,
    "prior_only_scoped_positive": 11,
    "not_established": 76,
}
for row in rows:
    if "reverification" in row:
        row["reverification"] = "Retained linked gates in the combined P65 verification"
base.update(linuxServiceSha256=pin, inventorySource="../p64/p64-binding-ledger.json",
            countsByStatus=dict(sorted(counts.items())), requiredAndPassed=run["requiredAndPassed"])
output.write_text(json.dumps(base,indent=2)+"\n",encoding="utf-8")
