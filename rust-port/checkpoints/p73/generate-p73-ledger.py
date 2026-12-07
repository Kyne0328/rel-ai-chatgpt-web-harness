"""Re-pin existing bounded action evidence to the fully verified P73 build."""
from collections import Counter
import json
from pathlib import Path
import sys

source, results, output = map(Path, sys.argv[1:])
base = json.loads(source.read_text())
run = json.loads((results / "verification.json").read_text())
pin = (results / "SERVICE.sha256").read_text().strip()
assert run["requiredAndPassed"] >= 231 and run["linuxServiceSha256"] == pin
rows = [r for bindings in base["bindings"].values() for r in bindings.values()]
assert len(rows) == 101 and Counter(r["status"] for r in rows) == {
    "current_scoped_positive": 14,
    "prior_only_scoped_positive": 11,
    "not_established": 76,
}
passed_gates = set(run["passedGates"])
assert len(passed_gates) == run["requiredAndPassed"]
gate = "inspect-diagnostics-language-count"
evidence = json.loads((results / (gate + ".json")).read_text())
assert gate in passed_gates and evidence["mode"] == "candidate"
assert evidence["serviceSha256"] == pin and evidence["stock"] == base["stockTagCommit"]
assert evidence["actualTaggedOrdinary"] and evidence["matches"] == 2 and evidence["refusals"] == 10
assert evidence["diagnosticsExecuted"] is False and evidence["wholeRepoClaim"] is False
assert evidence["noManifestOrProviderEvidence"] and evidence["fixtureUntouched"]
assert evidence["languages"] == {"javascript": 1, "python": 1, "rust": 6, "typescript": 2}
row = base["bindings"]["relai_inspect"]["diagnostics"]
assert row["status"] == "not_established"
row.update(status="current_scoped_positive", witnessGate=gate,
           scope="No-target filename language counts for a bounded exact mixed-language source-file grant; no commands, language servers, source, manifests, or repository-wide readiness.")
counts = Counter(r["status"] for r in rows)
assert counts == {"current_scoped_positive": 15, "prior_only_scoped_positive": 11, "not_established": 75}
for row in rows:
    if row["status"] == "current_scoped_positive":
        witnesses = row.get("witnessesAtP42", [])
        if "witnessGate" in row:
            witnesses = [*witnesses, row["witnessGate"]]
        assert witnesses and set(witnesses).issubset(passed_gates), row
        row["linkedWitnessGates"] = witnesses
        row["reverification"] = "Named bounded positive gates passed on the combined P73 binary"
base.update(linuxServiceSha256=pin, inventorySource="../p72/p72-binding-ledger.json",
            countsByStatus=dict(sorted(counts.items())), requiredAndPassed=run["requiredAndPassed"])
output.write_text(json.dumps(base,indent=2)+"\n",encoding="utf-8")
