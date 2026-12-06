"""Add a verified bounded Implementation result to the pinned P53 ledger."""
from collections import Counter
import json
from pathlib import Path
import sys

source, results, output = map(Path, sys.argv[1:])
base = json.loads(source.read_text())
verify = json.loads((results / "verification.json").read_text())
witness = json.loads((results / "marker-implementation.json").read_text())
pin = (results / "SERVICE.sha256").read_text().strip()
assert witness["candidateSha256"] == verify["linuxServiceSha256"] == pin
assert verify["requiredAndPassed"] == 128
assert witness["mode"] == "candidate"
assert witness["taggedImplementationFallbacks"] == witness["taggedParserImplementsRelations"] == witness["matched"] == 3
assert witness["scopeRefusals"] >= 19
bindings = base["bindings"]
row = bindings["relai_inspect"]["implementation"]
assert row == {"status":"not_established"}
row.update(
    status="current_scoped_positive",
    witnessGate="marker-implementation",
    scope="Exact granted Rust file; one explicit marker-trait implementation for a unit struct. No LSP, provider, or resolution parity.",
)
for family, actions in bindings.items():
    for r in actions.values():
        if "reverification" in r:
            r["reverification"] = "Retained linked gates in the combined P54 verification"
counts = Counter(r["status"] for family in bindings.values() for r in family.values())
assert counts == {"current_scoped_positive":14,"prior_only_scoped_positive":11,"not_established":76}
base.update(linuxServiceSha256=pin, inventorySource="../p53/p53-binding-ledger.json",
            countsByStatus=dict(sorted(counts.items())), requiredAndPassed=128)
output.write_text(json.dumps(base, indent=2) + "\n",encoding="utf-8")
