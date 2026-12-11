#!/usr/bin/env python3
"""No build/install/service: explicit DEB declaration and staged receipt tests."""
import copy
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
PACKAGER = ROOT / "scripts/package-native-desktop-linux.py"
PACKAGE = runpy.run_path(str(PACKAGER))
DECLARE = PACKAGE["declare_installed_read_owner"]
STAGE = PACKAGE["stage_service_resources"]
SMOKE = runpy.run_path(str(ROOT / "scripts/smoke-installed-native-desktop-linux.py"))
DECLARED = SMOKE["declared_deb_read_owner"]
SELECTION = SMOKE["require_deb_read_selection"]
MODULE = "src/mcp/installedReadOwnership.js"
UNSELECTED = b"export const INSTALLED_READ_OWNER = 'unselected';\n"
SELECTED = b"export const INSTALLED_READ_OWNER = 'linux-x64-deb-rust';\n"
EFFECT_PATHS = ("src/bridge/legacyRead.ts", "src/artifactResources.js")


class DebReadOwnership(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="relai-deb-read-owner-unit-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.stage = self.root / "resources"
        self.module = self.stage / MODULE
        self.module.parent.mkdir(parents=True)
        self.module.write_bytes(UNSELECTED)
        (self.stage / "unrelated.txt").write_bytes(b"unchanged")
        self.runtime = self.stage / "relai-service-runtime.json"
        self.receipt = {
            "schemaVersion": 1, "packageIdentity": "com.relai.mcp", "platform": "linux", "arch": "x64",
            "sourceManifestSha256": "preserved-unit-value", "files": [
                {"path": MODULE, "bytes": len(UNSELECTED), "sha256": hashlib.sha256(UNSELECTED).hexdigest(),
                 "executable": False},
                {"path": "unrelated.txt", "bytes": 9, "sha256": hashlib.sha256(b"unchanged").hexdigest(),
                 "executable": False},
            ],
        }
        self.original_effects = {}
        for relative in EFFECT_PATHS:
            data = (ROOT / relative).read_bytes()
            self.original_effects[relative] = data
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()
        self.binary = self.root / "relai-mcp"
        self.binary.write_bytes(b"inert owner fixture, never executable")
        self.owner_receipt = PACKAGE["canonical_action_receipt"](self.root, self.binary)
        self.resource_root = PACKAGE["release_contract"]()["resource_root"]

    def write_runtime(self):
        self.runtime.write_text(json.dumps(self.receipt) + "\n")

    def apply(self, owner="rust", root=None):
        DECLARE(self.stage, root or self.resource_root, owner, self.binary, self.owner_receipt)

    def test_default_does_not_infer_from_owner_files(self):
        before = self.runtime.read_bytes()
        self.apply(None)
        self.assertEqual(self.module.read_bytes(), UNSELECTED)
        self.assertEqual(self.runtime.read_bytes(), before)
        self.assertEqual((ROOT / MODULE).read_bytes(), UNSELECTED)
        for relative, original in self.original_effects.items():
            self.assertEqual((self.stage / relative).read_bytes(), original)

    def test_selected_changes_only_owners_and_their_receipt_entries(self):
        before = copy.deepcopy(self.receipt)
        self.apply()
        after = json.loads(self.runtime.read_bytes())
        self.assertEqual(self.module.read_bytes(), SELECTED)
        replacements = {MODULE: SELECTED, **PACKAGE["selected_read_effects"]()}
        for entry in before["files"]:
            if entry["path"] in replacements:
                data = replacements[entry["path"]]
                entry.update(bytes=len(data), sha256=hashlib.sha256(data).hexdigest())
                self.assertEqual((self.stage / entry["path"]).read_bytes(), data)
        self.assertEqual(after, before)
        self.assertEqual({entry["path"] for entry in after["files"]},
                         {file.relative_to(self.stage).as_posix() for file in self.stage.rglob("*")
                          if file.is_file() and file != self.runtime})
        self.assertEqual((self.stage / "unrelated.txt").read_bytes(), b"unchanged")
        for entry in after["files"]:
            data = (self.stage / entry["path"]).read_bytes()
            self.assertEqual(len(data), entry["bytes"])
            self.assertEqual(hashlib.sha256(data).hexdigest(), entry["sha256"])

    def test_invalid_selection_and_candidate_role_are_refused(self):
        before = self.module.read_bytes(), self.runtime.read_bytes()
        with self.assertRaises(SystemExit):
            self.apply("node")
        with self.assertRaises(SystemExit):
            self.apply(root=PACKAGE["candidate_contract"]()["resource_root"])
        self.assertEqual((self.module.read_bytes(), self.runtime.read_bytes()), before)

    def test_owner_receipt_and_declaration_must_match_before_any_write(self):
        self.binary.write_bytes(b"changed owner fixture")
        before = self.module.read_bytes(), self.runtime.read_bytes()
        with self.assertRaises(SystemExit):
            self.apply()
        self.assertEqual((self.module.read_bytes(), self.runtime.read_bytes()), before)

    def test_preselected_or_unreceipted_module_cannot_be_blessed(self):
        for change in ("preselected", "duplicate", "wrong-platform", "wrong-digest"):
            with self.subTest(change=change):
                self.module.write_bytes(SELECTED if change == "preselected" else UNSELECTED)
                receipt = copy.deepcopy(self.receipt)
                if change == "duplicate":
                    receipt["files"].append(copy.deepcopy(receipt["files"][0]))
                elif change == "wrong-platform":
                    receipt["platform"] = "darwin"
                elif change == "wrong-digest":
                    receipt["files"][0]["sha256"] = "0" * 64
                self.runtime.write_text(json.dumps(receipt) + "\n")
                before = self.module.read_bytes(), self.runtime.read_bytes()
                with self.assertRaises(SystemExit):
                    self.apply()
                self.assertEqual((self.module.read_bytes(), self.runtime.read_bytes()), before)

    def test_installed_gate_obeys_both_exact_package_roles(self):
        self.assertIs(DECLARED(self.module.read_bytes(), self.runtime.read_bytes()), False)
        self.assertIs(SELECTION(False, b"false"), False)
        self.apply()
        self.assertIs(DECLARED(self.module.read_bytes(), self.runtime.read_bytes()), True)
        self.assertIs(SELECTION(True, b"true"), True)
        # This tests the mandatory gate decision, not a real installed route.
        # Private dispatch and canonical-withheld runtime proof remain separate.
        for declared, observed in ((True, b"false"), (False, b"true"), (True, b""), (True, b"true\n")):
            with self.subTest(declared=declared, observed=observed):
                with self.assertRaises(RuntimeError):
                    SELECTION(declared, observed)

    def test_installed_gate_rejects_unsealed_or_foreign_declarations(self):
        self.apply()
        original = json.loads(self.runtime.read_bytes())
        cases = []
        for change in ("missing", "duplicate", "wrong-digest", "wrong-size", "executable", "foreign-role"):
            receipt = copy.deepcopy(original)
            declaration = SELECTED
            if change == "missing":
                receipt["files"] = []
            elif change == "duplicate":
                receipt["files"].append(copy.deepcopy(receipt["files"][0]))
            elif change == "wrong-digest":
                receipt["files"][0]["sha256"] = "0" * 64
            elif change == "wrong-size":
                receipt["files"][0]["bytes"] += 1
            elif change == "executable":
                receipt["files"][0]["executable"] = True
            else:
                declaration = b"export const INSTALLED_READ_OWNER = 'linux-x64-npm-rust';\n"
            cases.append((change, declaration, receipt))
        for key, value in (("schemaVersion", 2), ("platform", "darwin"), ("arch", "arm64"),
                           ("packageIdentity", "unrelated"), ("files", {})):
            receipt = copy.deepcopy(original)
            receipt[key] = value
            cases.append((key, SELECTED, receipt))
        for label, declaration, receipt in cases:
            with self.subTest(label=label):
                with self.assertRaises(RuntimeError):
                    DECLARED(declaration, json.dumps(receipt).encode())

    def test_installed_gate_compares_exact_archive_before_selector_probe(self):
        self.apply()
        selector = self.stage / "src/mcp/installedRustActions.ts"
        selector.write_bytes(b"inert selector fixture, never executed")
        self.binary.chmod(0o700)
        archive = self.root / "archive"
        for file in (selector, self.module, self.runtime, self.binary, self.owner_receipt):
            copied = archive / file.relative_to("/")
            copied.parent.mkdir(parents=True, exist_ok=True)
            copied.write_bytes(file.read_bytes())
        owner = SMOKE["selected_deb_read_owner"]
        real_stat = Path.stat

        def fixture_package_stat(file, *args, **kwargs):
            # Unit-only package UID substitution; no host path, chown, binary
            # execution, service or installed-runtime claim is involved.
            info = list(real_stat(file, *args, **kwargs))
            info[4] = 0
            return os.stat_result(info)

        with mock.patch.dict(owner.__globals__, RELEASE_INPUT=True, SERVICE_ROOT=self.stage), \
                mock.patch.object(Path, "stat", fixture_package_stat), \
                mock.patch.object(subprocess, "run", return_value=mock.Mock(stdout=b"true")) as probe:
            _, actual_sha = owner(self.root, archive)
            self.assertEqual(actual_sha, hashlib.sha256(self.binary.read_bytes()).hexdigest())
            self.assertEqual(probe.call_count, 1)
            probe.reset_mock()
            for file in (self.module, self.runtime):
                copied = archive / file.relative_to("/")
                original = copied.read_bytes()
                copied.write_bytes(original + b"\n")
                with self.subTest(file=file.name):
                    with self.assertRaisesRegex(RuntimeError, "differs from the exact release archive"):
                        owner(self.root, archive)
                    probe.assert_not_called()
                copied.write_bytes(original)

    def test_selected_legacy_effects_are_import_free_and_refuse(self):
        self.apply()
        (self.root / "package.json").write_text('{"type":"module"}\n')
        program = """
import assert from 'node:assert/strict';
const { relaiReadAsync } = await import('./src/bridge/legacyRead.ts');
const artifact = await import('./src/artifactResources.js');
const refused = error => error.code === 'LEGACY_READ_OWNER_REMOVED' && error.retryable === false;
for (const args of [{paths:['file']}, {ranges:[{path:'file',startLine:1}]}, {paths:['directory']},
                   {skill:'named'}, {outputRef:'retained'}, {paths:['file'],asResource:true}]) {
  await assert.rejects(relaiReadAsync({}, {}, args), refused);
}
assert.equal(artifact.ARTIFACT_RESOURCE_TEMPLATE, 'relai://artifact/{token}');
assert.equal(artifact.isArtifactResourceUri('relai://artifact/fixture'), true);
assert.equal(artifact.isArtifactResourceUri('relai://server/status'), false);
await assert.rejects(artifact.createArtifactResourceLink(), refused);
await assert.rejects(artifact.readArtifactResource(), refused);
"""
        result = subprocess.run(["node", "--no-warnings", "--input-type=module", "--eval", program],
                                cwd=self.stage, capture_output=True, text=True, check=False, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)
        for relative, original in self.original_effects.items():
            changed = (self.stage / relative).read_bytes()
            self.assertNotEqual(changed, original)
            self.assertNotIn(b"import ", changed)
            self.assertEqual((ROOT / relative).read_bytes(), original)
        self.assertEqual(hashlib.sha256((self.stage / EFFECT_PATHS[1]).read_bytes()).hexdigest(),
                         "ef4bb96ea53b52df08e086e90745c724ef2beace94a865a13aadb6abbab2519f")

    def test_selected_deb_refuses_a_second_compiled_legacy_body(self):
        (self.stage / "src/bridge/legacyRead.runtime.js").write_bytes(b"unwanted compiled body")
        before = self.module.read_bytes(), self.runtime.read_bytes()
        with self.assertRaisesRegex(SystemExit, "second compiled legacy Read body"):
            self.apply()
        self.assertEqual((self.module.read_bytes(), self.runtime.read_bytes()), before)

    def test_effect_receipts_preflight_before_any_owner_change(self):
        for change in ("missing", "duplicate", "changed-body", "symlink"):
            with self.subTest(change=change):
                effect = self.stage / EFFECT_PATHS[1]
                if effect.is_symlink():
                    effect.unlink()
                effect.write_bytes(self.original_effects[EFFECT_PATHS[1]])
                receipt = copy.deepcopy(self.receipt)
                if change == "missing":
                    receipt["files"] = [row for row in receipt["files"] if row["path"] != EFFECT_PATHS[1]]
                elif change == "duplicate":
                    receipt["files"].append(copy.deepcopy(receipt["files"][-1]))
                elif change == "changed-body":
                    effect.write_bytes(b"changed unselected body")
                else:
                    effect.unlink()
                    effect.symlink_to(ROOT / EFFECT_PATHS[1])
                self.runtime.write_text(json.dumps(receipt) + "\n")
                before = self.module.read_bytes(), self.runtime.read_bytes(), (self.stage / EFFECT_PATHS[0]).read_bytes()
                with self.assertRaises(SystemExit):
                    self.apply()
                self.assertEqual((self.module.read_bytes(), self.runtime.read_bytes(),
                                  (self.stage / EFFECT_PATHS[0]).read_bytes()), before)

    def test_pipeline_keeps_verifier_after_explicit_declaration(self):
        events = []
        previous = STAGE.__globals__["run"]

        def observe_run(*argv):
            if argv[1] == "--input-type=module":
                return previous(*argv)  # Read only the shared build-time constants.
            events.append(str(argv[1]))
            expected = UNSELECTED if len(events) == 1 else SELECTED
            self.assertEqual(self.module.read_bytes(), expected)
            return ""

        STAGE.__globals__["run"] = observe_run
        try:
            files = STAGE(self.stage, self.resource_root, installed_read_owner="rust",
                          canonical_binary=self.binary, canonical_receipt=self.owner_receipt)
        finally:
            STAGE.__globals__["run"] = previous
        self.assertEqual(events, [str(PACKAGE["RESOURCE_STAGE_SCRIPT"]), str(PACKAGE["RESOURCE_VERIFY_SCRIPT"])])
        self.assertIn(self.resource_root + "/" + MODULE, files)
        self.assertIn(self.resource_root + "/relai-service-runtime.json", files)

    def test_cli_requires_release_role_before_inspecting_inputs(self):
        result = subprocess.run([sys.executable, "-B", str(PACKAGER), "--installed-read-owner", "rust",
                                 "absent-desktop", "absent-mcp", str(self.root / "absent.deb")],
                                capture_output=True, text=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("requires --release or --release-input", result.stderr)
        self.assertFalse((self.root / "absent.deb").exists())


if __name__ == "__main__":
    unittest.main()
