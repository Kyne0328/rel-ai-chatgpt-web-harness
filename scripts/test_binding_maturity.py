"""Unit tests for exact cutover counts; no live workspaces or tools are invoked."""
from copy import deepcopy
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("binding_maturity", ROOT / "scripts" / "binding-maturity.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
DATA = ROOT / "docs" / "cutover"


class BindingMaturityTest(unittest.TestCase):
    def setUp(self):
        self.registry = module.load(DATA / "tagged-bindings.json")
        self.build = module.load(DATA / "verified-build.json")
        self.key = "relai_read:default"
        self.unknown = "relai_work:history"

    def test_published_report_and_counts(self):
        result = module.report(self.registry, self.build)
        with tempfile.TemporaryDirectory() as t:
            actual = Path(t) / "generated.json"
            module.save(actual, result)
            self.assertEqual(actual.read_bytes(), (DATA / "binding-maturity.json").read_bytes())
        self.assertEqual(result["publicBindings"], 101)
        self.assertEqual(result["publicFamilies"], 16)
        self.assertEqual(result["exactlyAtStage"], {0: 0, 1: 15, 2: 0, 3: 0, 4: 0, 5: 0})
        self.assertEqual(result["cumulativeConfirmedAtLeast"], {0: 15, 1: 15, 2: 0, 3: 0, 4: 0, 5: 0})
        self.assertEqual(result["unverifiedStageBindings"], 86)
        self.assertEqual(result["bindings"]["relai_work:begin"]["scopedEvidence"], "prior_only")
        self.assertIsNone(result["bindings"]["relai_work:begin"]["stage"])
        self.assertIsNone(result["bindings"][self.unknown]["stage"])

    def test_duplicate_and_substituted_binding_rejected(self):
        altered = deepcopy(self.registry)
        altered["bindings"][0] = altered["bindings"][1]
        with self.assertRaisesRegex(ValueError, "distinct sorted"):
            module.report(altered, self.build)
        altered = deepcopy(self.registry)
        altered["bindings"] = sorted(altered["bindings"][1:] + ["relai_browser:invented"])
        with self.assertRaisesRegex(ValueError, "differ from the tagged"):
            module.report(altered, self.build)
        with self.assertRaisesRegex(ValueError, "duplicate JSON"):
            module.unique([("relai_read:default", 1), ("relai_read:default", 2)])

    def test_bad_build_evidence_rejected(self):
        self.build["boundedCurrentRustWitnesses"]["relai_unknown:invalid"] = ["positive"]
        with self.assertRaisesRegex(ValueError, "do not match"):
            module.report(self.registry, self.build)

    def make_index(self, d, key, stages, mutate_receipt=lambda _: None, mutate_closure=lambda _: None):
        folder = d / "receipts"
        folder.mkdir(exist_ok=True)
        metadata = {f: self.build[f] for f in ("stockTagCommit", "candidateCommit", "linuxServiceSha256")}
        milestones = []
        for stage in stages:
            item = {"binding": key, "stage": stage, "kind": module.MILESTONE_KINDS[stage],
                    "gate": f"ci-sample-stage-{stage}"}
            path = folder / "pending.json"
            receipt = {**metadata, **item, "passed": True}
            if stage == 2:
                receipt["productionDispatch"] = {
                    "entrypoint": "installed-production-default", "method": "tools/call", "transport": "stdio",
                    "routedBinding": key, "handler": "rust", "serviceSha256": metadata["linuxServiceSha256"],
                    "usedLegacyFallback": False, "releaseArtifactSha256": "a" * 64,
                    "implementationCrate": "crates/relai-test-service",
                }
                closure = {"schemaVersion": 1, "guard": "canonical-rust-dependency-closure", "passed": True,
                           "checkedCanonicalCrates": ["crates/relai-test-service"],
                           "inputsSha256": {"crates/relai-test-service/Cargo.toml": "f" * 64},
                           "violations": []}
                mutate_closure(closure)
                module.save(path, closure)
                closure_pin = module.digest(path)
                path.rename(folder / (closure_pin + ".json"))
                receipt["canonicalClosureSha256"] = closure_pin
                self.closure_receipt = closure
                mutate_receipt(receipt)
            module.save(path, receipt)
            pin = module.digest(path)
            path.rename(folder / (pin + ".json"))
            milestones.append({**item, "receiptSha256": pin})
        index = d / "index.json"
        module.save(index, {**metadata, "evidenceVersion": 1, "bindingMilestones": milestones})
        return index

    def test_verified_zero_not_unknown(self):
        with tempfile.TemporaryDirectory() as t:
            index = self.make_index(Path(t), self.unknown, [0])
            result = module.report(self.registry, self.build, index)
            self.assertEqual(result["bindings"][self.unknown]["stage"], 0)
            self.assertEqual(result["exactlyAtStage"][0], 1)
            self.assertEqual(result["unverifiedStageBindings"], 85)
            contradictory = self.make_index(Path(t), self.key, [0])
            with self.assertRaisesRegex(ValueError, "contradictory"):
                module.report(self.registry, self.build, contradictory)

    def test_qualified_evidence_required_at_each_stage(self):
        with tempfile.TemporaryDirectory() as t:
            directory = Path(t)
            index = self.make_index(directory, self.key, [3])
            with self.assertRaisesRegex(ValueError, "prerequisite"):
                module.report(self.registry, self.build, index)
            index = self.make_index(directory, self.key, [2, 3, 4, 5])
            with patch.object(module, "replay_closure", return_value=self.closure_receipt) as guard:
                result = module.report(self.registry, self.build, index, directory)
                guard.assert_called_once_with(directory, self.build["candidateCommit"])
            self.assertEqual(result["bindings"][self.key]["stage"], 5)
            self.assertEqual([result["cumulativeConfirmedAtLeast"][i] for i in range(1, 6)], [15, 1, 1, 1, 1])
            row = module.load(index)["bindingMilestones"][0]
            (directory / "receipts" / (row["receiptSha256"] + ".json")).write_text("{}")
            with self.assertRaisesRegex(ValueError, "changed milestone receipt"):
                module.report(self.registry, self.build, index)

    def test_layout_or_direct_smoke_is_not_a_production_dispatch(self):
        with tempfile.TemporaryDirectory() as t:
            directory = Path(t)
            index = self.make_index(directory, self.key, [2], lambda r: r.pop("productionDispatch"))
            with self.assertRaisesRegex(ValueError, "observed installed MCP dispatch"):
                module.report(self.registry, self.build, index)
            controls = {
                "entrypoint": "direct-developer-service",
                "method": "tools/list",
                "transport": "internal",
                "routedBinding": self.unknown,
                "handler": "node",
                "serviceSha256": "b" * 64,
                "usedLegacyFallback": True,
                "releaseArtifactSha256": "",
            }
            for field, outside_production in controls.items():
                with self.subTest(field=field):
                    index = self.make_index(directory, self.key, [2],
                        lambda r: r["productionDispatch"].update({field: outside_production}))
                    with self.assertRaisesRegex(ValueError, "through the installed production default"):
                        module.report(self.registry, self.build, index)
            index = self.make_index(directory, self.key, [2])
            with patch.object(module, "replay_closure", return_value=self.closure_receipt):
                row = module.report(self.registry, self.build, index, directory)["bindings"][self.key]
            self.assertEqual(row["stage"], 2)
            self.assertEqual(row["milestones"][2]["canonicalClosure"]["implementationCrate"],
                             "crates/relai-test-service")
            self.assertEqual(row["milestones"][2]["productionDispatch"]["routedBinding"], self.key)

    def test_stage_two_rejects_missing_noncanonical_or_nonmatching_closure(self):
        with tempfile.TemporaryDirectory() as t:
            directory = Path(t)
            for mutate in (
                lambda r: r.pop("canonicalClosureSha256"),
                lambda r: r["productionDispatch"].update(implementationCrate="rust-port/stage/relai-service"),
            ):
                index = self.make_index(directory, self.key, [2], mutate_receipt=mutate)
                with self.assertRaisesRegex(ValueError, "canonical dependency closure"):
                    module.report(self.registry, self.build, index, directory)
            for violation in ("legacy-path-dependency", "cross-crate-path-import"):
                index = self.make_index(directory, self.key, [2], mutate_closure=lambda rec:
                    rec.update(passed=False, violations=[{"kind": violation}]))
                with self.assertRaisesRegex(ValueError, "does not pass"):
                    module.report(self.registry, self.build, index, directory)
            index = self.make_index(directory, self.key, [2])
            with self.assertRaisesRegex(ValueError, "requires a checkout"):
                module.report(self.registry, self.build, index)
            with patch.object(module, "replay_closure", return_value={}):
                with self.assertRaisesRegex(ValueError, "does not match replay"):
                    module.report(self.registry, self.build, index, directory)

    def test_live_git_head_is_independent_of_pinned_counts(self):
        with tempfile.TemporaryDirectory() as t:
            repo = Path(t)
            subprocess.run(["git", "-C", str(repo), "init", "-q"], check=True)
            def commit(label):
                subprocess.run(["git", "-C", str(repo), "-c", "user.name=Ledger test",
                    "-c", "user.email=ledger@example.invalid", "-c", "commit.gpgsign=false",
                    "commit", "-q", "--allow-empty", "-m", label], check=True)
            commit("verified candidate")
            verified = module.git_output(repo, "rev-parse", "HEAD").decode().strip()
            matching = module.head_verification(repo, verified)
            self.assertEqual(matching["status"], "current_head_matches_verified_candidate")
            commit("unverified current")
            stale = module.head_verification(repo, verified)
            self.assertEqual(stale["status"], "current_head_not_reverified")
            self.assertNotEqual(stale["currentHeadCommit"], verified)
            self.assertEqual(stale["latestVerifiedCandidateCommit"], verified)
            self.assertEqual(stale["maturityCountsApplyToCommit"], verified)

    def test_other_candidates_do_not_promote_current(self):
        with tempfile.TemporaryDirectory() as t:
            index = self.make_index(Path(t), self.key, [2])
            data = module.load(index)
            data["candidateCommit"] = "9" * 40
            module.save(index, data)
            with self.assertRaisesRegex(ValueError, "different candidate"):
                module.report(self.registry, self.build, index)


if __name__ == "__main__":
    unittest.main()
