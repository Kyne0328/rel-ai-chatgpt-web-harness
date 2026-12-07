"""Re-pin existing bounded action evidence to the fully verified P84 build."""
from collections import Counter
import json
from pathlib import Path
import sys

source, results, output = map(Path, sys.argv[1:])
base = json.loads(source.read_text())
run = json.loads((results / "verification.json").read_text())
pin = (results / "SERVICE.sha256").read_text().strip()
assert run["requiredAndPassed"] == 306 and run["linuxServiceSha256"] == pin
rows = [r for bindings in base["bindings"].values() for r in bindings.values()]
counts = Counter(r["status"] for r in rows)
assert len(rows) == 101 and counts == {
    "current_scoped_positive": 15,
    "prior_only_scoped_positive": 11,
    "not_established": 75,
}
passed_gates = set(run["passedGates"])
assert len(passed_gates) == run["requiredAndPassed"]
for row in rows:
    if row["status"] == "current_scoped_positive":
        witnesses = row.get("witnessesAtP42", [])
        if "witnessGate" in row:
            witnesses = [*witnesses, row["witnessGate"]]
        assert witnesses and set(witnesses).issubset(passed_gates), row
        row["linkedWitnessGates"] = witnesses
        row["reverification"] = "Named bounded positive gates passed on the combined P84 binary"
workflow_gates = [s.strip() for s in (Path(__file__).with_name("p84-workflow-gates.txt")).read_text().splitlines() if s.strip()]
assert workflow_gates and len(workflow_gates) == len(set(workflow_gates))
assert set(workflow_gates).issubset(passed_gates), set(workflow_gates) - passed_gates
base["newLinkedBackendWorkflowGates"] = workflow_gates
base.update(linuxServiceSha256=pin, inventorySource="../p83/p83-binding-ledger.json",
            countsByStatus=dict(sorted(counts.items())), requiredAndPassed=run["requiredAndPassed"])
output.write_text(json.dumps(base,indent=2)+"\n",encoding="utf-8")
