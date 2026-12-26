"""Unit tests for exact cutover counts; no live workspaces or tools are invoked."""
from copy import deepcopy
import importlib.util
import json
import os
import re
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
        self.unknown = "relai_computer:observe"

    def test_published_report_and_counts(self):
        with tempfile.TemporaryDirectory() as t:
            # A ledger-only commit is newer than the measured executable.
            # Use the explicitly supplied checkout, or only local Git objects.
            checkout = os.environ.get("RELAI_VERIFIED_CHECKOUT")
            if not checkout:
                checkout = Path(t) / "candidate"
                subprocess.run(["git", "clone", "--local", "--shared", "--quiet",
                                "--no-checkout", str(ROOT), str(checkout)], check=True)
                subprocess.run(["git", "-C", str(checkout), "checkout", "--quiet",
                                "--detach", self.build["candidateCommit"]], check=True)
            windows_index = DATA / "windows-native-effects.json"
            windows = module.load(windows_index)
            windows_checkout = os.environ.get("RELAI_WINDOWS_VERIFIED_CHECKOUT")
            if not windows_checkout:
                windows_checkout = Path(t) / "windows-candidate"
                subprocess.run(["git", "clone", "--local", "--shared", "--quiet",
                                "--no-checkout", str(ROOT), str(windows_checkout)], check=True)
                subprocess.run(["git", "-C", str(windows_checkout), "checkout", "--quiet",
                                "--detach", windows["candidateCommit"]], check=True)
            result = module.report(self.registry, self.build, DATA / "milestones.json", Path(checkout),
                                   windows_index, Path(windows_checkout))
            actual = Path(t) / "generated.json"
            module.save(actual, result)
            self.assertEqual(actual.read_bytes(), (DATA / "binding-maturity.json").read_bytes())
        self.assertEqual(result["publicBindings"], 101)
        self.assertEqual(result["publicFamilies"], 16)
        self.assertEqual(result["exactlyAtStage"], {0: 0, 1: 0, 2: 101, 3: 0, 4: 0, 5: 0})
        self.assertEqual(result["cumulativeConfirmedAtLeast"], {0: 101, 1: 101, 2: 101, 3: 0, 4: 0, 5: 0})
        self.assertEqual(result["unverifiedStageBindings"], 0)
        self.assertEqual(result["scopedEvidenceCounts"], {"current": 84, "windows_current": 17})
        self.assertEqual(result["windowsNativeEffectEvidence"]["nativeEffectCount"], 17)
        self.assertEqual(result["windowsNativeEffectEvidence"]["sameCandidateLinuxContinuity"]["reverifiedBindings"], 84)
        self.assertEqual(result["bindings"][self.key]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_work:begin"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_changes:tidy_run"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_changes:restore"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_process:start"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_compose:default"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_publish:commit"]["stage"], 2)
        for binding in ("relai_edit:default", "relai_computer:stop", "relai_computer:approve_app",
                        "relai_computer:revoke_app", "relai_ui:stop", "relai_ui:viewport", "relai_ui:snapshot",
                        "relai_ui:reload", "relai_ui:screenshot", "relai_ui:navigate", "relai_ui:start", "relai_ui:interact", "relai_ui:console"):
            self.assertEqual(result["bindings"][binding]["scopedEvidence"], "current")
            self.assertEqual(result["bindings"][binding]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:tabs"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:close_tab"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:open_tab"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:snapshot"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:start"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:download"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_computer:batch"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:upload"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:screenshot"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:interact"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_desktop:open_uri"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_desktop:reveal_path"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_desktop:open_path"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_desktop:launch_application"]["stage"], 2)
        self.assertEqual(result["bindings"]["relai_browser:tabs"]["scopedEvidence"], "current")
        self.assertEqual(result["bindings"]["relai_ui:network"]["stage"], 2)
        for binding in module.WINDOWS_NATIVE_BINDINGS:
            self.assertEqual(result["bindings"][binding]["stage"], 2, binding)
            self.assertEqual(result["bindings"][binding]["scopedEvidence"], "windows_current", binding)
            self.assertEqual(result["bindings"][binding]["milestones"][2]["productionDispatch"]["handler"],
                             "rust-native-effect", binding)
            self.assertEqual(result["bindings"][binding]["milestones"][2]["productionDispatch"]["publicAdmissionLayer"],
                             "node", binding)

    def test_windows_effect_requires_all_bindings_and_real_witness_markers(self):
        index = module.load(DATA / "windows-native-effects.json")
        pin = index["receiptSha256"]
        authentic = module.load(DATA / "receipts" / f"{pin}.json")
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            (root / "receipts").mkdir()
            index_path = root / "windows-native-effects.json"

            def check(index_row, receipt_row=None):
                if receipt_row is not None:
                    module.save(root / "receipts" / (module.sha256((json.dumps(receipt_row, indent=2, sort_keys=True) + "\n").encode()).hexdigest() + ".json"), receipt_row)
                    index_row["receiptSha256"] = module.sha256((json.dumps(receipt_row, indent=2, sort_keys=True) + "\n").encode()).hexdigest()
                module.save(index_path, index_row)
                with self.assertRaises(ValueError):
                    module.windows_native_effect_milestones(index_path,
                        self.registry["bindings"], None, set(self.build["boundedCurrentRustWitnesses"]))

            # A mostly-successful hosted Windows job cannot be promoted as 101/101.
            short = deepcopy(index)
            short["bindings"].pop()
            check(short)

            forged = deepcopy(authentic)
            forged["nativeEffectMarkers"] = forged["nativeEffectMarkers"][:1]
            check(deepcopy(index), forged)

            # Never count stale Linux bindings as current on a newer Windows source.
            changed = deepcopy(authentic)
            changed["sameCandidateLinuxContinuity"]["verifiedBindings"].pop()
            check(deepcopy(index), changed)

    def test_published_build_matches_installed_binding_measurements(self):
        def receipt(pin):
            path = DATA / "receipts" / (pin + ".json")
            self.assertEqual(module.digest(path), pin)
            return module.load(path)

        pins = self.build["sourceArtifactsSha256"]
        linked = receipt(pins["linkedVerification"])
        scoped = receipt(pins["boundedLedger"])
        self.assertEqual(scoped["priorVerifiedBuildSha256"],
                         "1706e967220eb593c1a2e09181ae86b72178d2d7d18d6d584ced17e966565acf")
        previous = receipt(scoped["priorVerifiedBuildSha256"])
        self.assertEqual(len(previous["boundedCurrentRustWitnesses"]), 83)
        self.assertEqual(set(self.build["boundedCurrentRustWitnesses"]) - set(previous["boundedCurrentRustWitnesses"]),
                         {"relai_desktop:launch_application"})
        for source in (linked, scoped):
            for field in ("stockTagCommit", "candidateCommit", "linuxServiceSha256"):
                self.assertEqual(source[field], self.build[field])
        self.assertNotEqual(previous["linuxServiceSha256"], self.build["linuxServiceSha256"])
        rows = {f"{name}:{action}": row for name, actions in scoped["bindings"].items()
                for action, row in actions.items()}
        self.assertEqual(sorted(rows), self.registry["bindings"])
        self.assertEqual(scoped["countsByStatus"], {
            kind: sum(row["status"] == kind for row in rows.values())
            for kind in ("current_scoped_positive", "prior_only_scoped_positive", "not_established")
        })
        current = {key: row["linkedWitnessGates"] for key, row in rows.items()
                   if row["status"] == "current_scoped_positive"}
        self.assertEqual(current, self.build["boundedCurrentRustWitnesses"])
        self.assertEqual(linked["passedGates"], sorted(gate for gates in current.values() for gate in gates))
        self.assertEqual(linked["requiredAndPassed"], len(linked["passedGates"]))
        self.assertEqual(linked["requiredAndPassed"], self.build["verifiedGateCount"])
        prior = set(previous["boundedCurrentRustWitnesses"]) | set(previous["boundedPriorOnlyWitnesses"])
        self.assertEqual(sorted(prior - current.keys()), self.build["boundedPriorOnlyWitnesses"])
        self.assertEqual(sorted(k for k, row in rows.items() if row["status"] == "prior_only_scoped_positive"),
                         self.build["boundedPriorOnlyWitnesses"])
        entries = module.load(DATA / "milestones.json")["bindingMilestones"]
        expected = {self.key: ("READ", [13, 27, 14, 15, 16, 23, 32]),
                    "relai_snapshot:default": ("SNAPSHOT", [40, 41]),
                    "relai_search:text": ("SEARCH", [50, 51, 52, 53]),
                    "relai_exec:default": ("EXEC", [26]),
                    "relai_process:list": ("PROCESS_LIST", [70, 71]),
                    "relai_changes:replay": ("REPLAY", [60, 61]),
                    "relai_work:history": ("HISTORY", [80, 81, 82]),
                    "relai_process:read": ("PROCESS_READ", [74, 75, 78, 232]),
                    "relai_work:goal_status": ("GOAL_STATUS", [110, 111]),
                    "relai_validate:diagnostics": ("DIAGNOSTICS", [90, 91]),
                    "relai_work:result": ("RESULT", [101, 102, 182, 222, 262, 272, 276, 292, 312, 372, 382, 392, 412, 422, 432]),
                    "relai_changes:checkpoint": ("CHECKPOINT", [64, 66]),
                    "relai_validate:checks": ("CHECKS", [120, 121]),
                    "relai_changes:diff": ("DIFF", [130, 131, 132, 133]),
                    "relai_work:status": ("STATUS", [17, 31, 33, 43, 65, 83, 92, 100, 103, 122, 140, 141, 142,
                                                   152, 181, 221, 261, 271, 275, 291, 311, 371, 381, 391, 411, 421, 431]),
                    "relai_validate:http": ("VALIDATE_HTTP", [150, 151]),
                    "relai_changes:tidy_plan": ("TIDY_PLAN", [160, 161]),
                    "relai_work:plan": ("PLAN", [170, 171]),
                    "relai_inspect:diagnostics": ("INSPECT_DIAGNOSTICS", [180]),
                    "relai_work:goal_pause": ("GOAL_PAUSE", [190, 191]),
                    "relai_computer:status": ("COMPUTER_STATUS", [200, 201]),
                    "relai_work:context": ("CONTEXT", [210]),
                    "relai_inspect:symbol": ("INSPECT_SYMBOL", [220]),
                    "relai_process:write": ("PROCESS_WRITE", [230, 231]),
                    "relai_work:goal_stop": ("GOAL_STOP", [240, 241, 242, 243]),
                    "relai_work:stop": ("WORK_STOP", [250, 251]),
                    "relai_inspect:hover": ("INSPECT_HOVER", [260]),
                    "relai_inspect:references": ("INSPECT_REFERENCES", [270, 274]),
                    "relai_work:goal_resume": ("GOAL_RESUME", [280, 281]),
                    "relai_inspect:definition": ("INSPECT_DEFINITION", [290]),
                    "relai_work:goal_update": ("GOAL_UPDATE", [300, 301, 303]),
                    "relai_inspect:implementation": ("INSPECT_IMPLEMENTATION", [310]),
                    "relai_work:cancel": ("WORK_CANCEL", [320, 321]),
                    "relai_publish:draft_pr": ("DRAFT_PR", [330, 331]),
                    "relai_browser:status": ("BROWSER_STATUS", [340, 341]),
                    "relai_process:stop": ("PROCESS_STOP", [360, 361]),
                    "relai_inspect:impact": ("INSPECT_IMPACT", [380]),
                    "relai_inspect:related": ("INSPECT_RELATED", [390]),
                    "relai_inspect:trace": ("INSPECT_TRACE", [370]),
                    "relai_inspect:audit": ("INSPECT_AUDIT", [410]),
                    "relai_inspect:architecture": ("INSPECT_ARCHITECTURE", [420]),
                    "relai_search:semantic": ("SEARCH_SEMANTIC", [430]),
                    "relai_work:finish": ("WORK_FINISH", [351, 353]),
                    "relai_work:complete": ("WORK_COMPLETE", [354, 355]),
                    "relai_work:begin": ("BEGIN", [12, 30, 112, 114, 192, 194, 302, 322, 350, 352, 440]),
                    "relai_changes:tidy_run": ("TIDY_RUN", [470, 471]),
                    "relai_changes:restore": ("RESTORE", [460, 461]),
                    "relai_process:start": ("PROCESS_START", [73]),
                    "relai_compose:default": ("COMPOSE", [14, 52]),
                    "relai_publish:commit": ("COMMIT", [480, 481]),
                    "relai_edit:default": ("EDIT", [162, 485]),
                    "relai_computer:stop": ("COMPUTER_STOP", [510]),
                    "relai_ui:stop": ("UI_STOP", [520]),
                    "relai_ui:viewport": ("UI_VIEWPORT", [550]),
                    "relai_computer:approve_app": ("COMPUTER_APPROVE_APP", [530]),
                    "relai_computer:revoke_app": ("COMPUTER_REVOKE_APP", [536]),
                    "relai_ui:snapshot": ("UI_SNAPSHOT", [570]),
                    "relai_ui:reload": ("UI_RELOAD", [580]),
                    "relai_ui:screenshot": ("UI_SCREENSHOT", [590]),
                    "relai_ui:navigate": ("UI_NAVIGATE", [600]),
                    "relai_ui:start": ("UI_START", [521]),
                    "relai_ui:interact": ("UI_INTERACT", [620]),
                    "relai_ui:console": ("UI_CONSOLE", [632, 633]),
                    "relai_browser:tabs": ("BROWSER_TABS", [640, 727]),
                    "relai_publish:push": ("PUSH", [490]),
                    "relai_computer:displays": ("COMPUTER_DISPLAYS", [660, 661]),
                    "relai_ui:network": ("UI_NETWORK", [630, 631]),
                    "relai_browser:close_tab": ("BROWSER_CLOSE_TAB", [668]),
                    "relai_browser:navigate": ("BROWSER_NAVIGATE", [680]),
                    "relai_browser:handoff": ("BROWSER_HANDOFF", [720]),
                    "relai_browser:open_tab": ("BROWSER_OPEN_TAB", [645, 654]),
                    "relai_browser:snapshot": ("BROWSER_SNAPSHOT", [710, 711]),
                    "relai_browser:resume": ("BROWSER_RESUME", [677]),
                    "relai_browser:stop": ("BROWSER_STOP", [646, 703]),
                    "relai_browser:start": ("BROWSER_START", [644, 700, 701]),
                    "relai_browser:download": ("BROWSER_DOWNLOAD", [770]),
                    "relai_computer:batch": ("COMPUTER_BATCH", [661, 780]),
                    "relai_browser:upload": ("BROWSER_UPLOAD", [760]),
                    "relai_browser:screenshot": ("BROWSER_SCREENSHOT", [690, 691]),
                    "relai_browser:interact": ("BROWSER_INTERACT", [766, 767]),
                    "relai_desktop:open_uri": ("DESKTOP_OPEN_URI", [811, 812, 813, 814]),
                    "relai_desktop:reveal_path": ("DESKTOP_REVEAL", [804, 805]),
                    "relai_desktop:open_path": ("DESKTOP_OPEN_PATH", [821, 822]),
                    "relai_desktop:launch_application": ("DESKTOP_APPLICATION", [831, 832])}
        self.assertEqual([e["binding"] for e in entries], list(expected))
        lines = linked["measurements"]
        self.assertEqual(set(current), set(expected))
        self.assertEqual(linked["requiredAndPassed"], 2 * len(expected))
        self.assertEqual(sum("_DISPATCH=" in line for line in lines), 2 * len(expected))
        # Compose and the paired Batch/Displays fixture share only their exact nested request IDs.
        pairs = [(probe, binding) for binding, (_, probes) in expected.items() for probe in probes]
        self.assertEqual(len(pairs), 201)
        self.assertEqual(len(set(pairs)), 201)
        self.assertEqual(len({probe for probe, _ in pairs}), 198)
        self.assertEqual({pair for pair in pairs if pair[0] in (14, 52, 661, 780)}, {
            (14, "relai_compose:default"), (14, "relai_read:default"),
            (52, "relai_compose:default"), (52, "relai_search:text"),
            (661, "relai_computer:batch"), (661, "relai_computer:displays"),
            (780, "relai_computer:batch"),
        })
        self.assertEqual(linked["dispatchProbeAssociationsPerLifecycle"], len(pairs))
        # One owner-loss proof in each lifecycle. Two copies from just
        # one installation do not prove the other installed default.
        boundary, = [i for i, line in enumerate(lines) if line.startswith("RELAI_LINUX_DEB_IN_PLACE_UPGRADE=")]
        installs = {"upgrade": lines[:boundary], "fresh": lines[boundary + 1:]}
        self.assertEqual(lines.count("RELAI_NATIVE_DEB_DIFF_PAYLOAD=rust-default no-legacy-public-diff "
                                     f"artifact_sha256={linked['releaseArtifactSha256']}"), 1)
        self.assertEqual(lines.count("RELAI_NATIVE_DEB_TIDY_PLAN_PAYLOAD=rust-default no-legacy-planner "
                                     f"artifact_sha256={linked['releaseArtifactSha256']}"), 1)
        self.assertEqual(lines.count("RELAI_NATIVE_DEB_TIDY_RUN_PAYLOAD=rust-default no-legacy-apply "
                                     f"artifact_sha256={linked['releaseArtifactSha256']}"), 1)
        self.assertEqual(lines.count("RELAI_NATIVE_DEB_COMMIT_PAYLOAD=rust-default no-legacy-commit "
                                     f"artifact_sha256={linked['releaseArtifactSha256']}"), 1)
        for lifecycle, section in installs.items():
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_INTERACT_OWNER_LOSS="
                                           "same-peer-tabs foreign-and-user-denied one-click restored closed"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_SCREENSHOT_OWNER_LOSS="
                                           "same-app authenticated denied restored closed"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_UPLOAD_OWNER_LOSS="
                                           "denied retained-late-read context-released"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_DOWNLOAD_OWNER_LOSS="
                                           "single-fetch generated-file denied same-tab restored cleaned"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_START_OWNER_LOSS="
                                           "same-app authenticated denied restored closed"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_RESUME_OWNER_LOSS="
                                           "same-app authenticated denied handoff-retained restored"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_STOP_OWNER_LOSS="
                                           "same-app authenticated denied restored reaped"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_OPEN_TAB_OWNER_LOSS="
                                           "same-app authenticated denied no-navigation restored closed"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_SNAPSHOT_OWNER_LOSS="
                                           "same-app authenticated denied restored closed"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_NAVIGATE_OWNER_LOSS="
                                           "same-app authenticated denied same-tab redacted redirect"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_HANDOFF_OWNER_LOSS="
                                           "same-app authenticated denied control-unchanged restored closed"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_BROWSER_CLOSE_TAB_OWNER_LOSS="
                                           "same-app authenticated denied active-tab-and-survivor"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_PUSH_OWNER_LOSS="
                                           "same-app authenticated denied restored bare-local-only"), 1, lifecycle)
            self.assertFalse(any(line.startswith("RELAI_INSTALLED_DEB_COMPUTER_BATCH_OWNER_LOSS=")
                                 for line in section), lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_DISPLAYS_OWNER_LOSS="
                                           "same-app direct-and-batch denied no-metadata"), 1, lifecycle)
            self.assertEqual(sum(bool(re.match(r"RELAI_INSTALLED_DEB_[A-Z_]+_OWNER_LOSS=", line))
                                 for line in section), 76, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_COMMIT_OWNER_LOSS="
                                           "same-app authenticated denied restored scoped-index"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_PROCESS_START_OWNER_LOSS="
                                           "same-app authenticated denied unchanged restored"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_OWNER_LOSS=same-app authenticated read compose "
                                           "artifact-denied restored evidence=response-behavior-only"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_TIDY_RUN_OWNER_LOSS="
                                           "same-app authenticated implicit-denied unchanged-target-plan-journal"),
                             1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_RESTORE_OWNER_LOSS="
                                           "same-app authenticated denied restored index-preserved"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_PLAN_OWNER_LOSS="
                                           "same-app authenticated denied unchanged-plan"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_TIDY_PLAN_OWNER_LOSS="
                                           "same-app authenticated implicit-denied unchanged-shelf-journal"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_DIFF_OWNER_LOSS="
                                           "same-app authenticated implicit-denied"), 1, lifecycle)
            self.assertEqual(sum(line.startswith("RELAI_INSTALLED_DEB_OWNER_LOSS=") for line in section), 1)
            self.assertEqual(sum(line.startswith("RELAI_INSTALLED_DEB_EXEC_OWNER_LOSS=") for line in section), 1)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_CHECKPOINT_OWNER_LOSS="
                                           "same-app authenticated denied unchanged-shelf"), 1, lifecycle)
            for marker in ("SEARCH", "REPLAY", "PROCESS_LIST", "HISTORY", "PROCESS_READ",
                           "GOAL_STATUS", "DIAGNOSTICS", "RESULT", "CHECKS", "STATUS", "VALIDATE_HTTP",
                           "INSPECT_DIAGNOSTICS", "COMPUTER_STATUS", "CONTEXT", "INSPECT_SYMBOL",
                           "PROCESS_WRITE", "WORK_STOP", "INSPECT_HOVER", "INSPECT_REFERENCES",
                           "INSPECT_DEFINITION", "INSPECT_IMPLEMENTATION", "BROWSER_STATUS",
                           "INSPECT_IMPACT", "INSPECT_RELATED", "INSPECT_TRACE", "INSPECT_AUDIT",
                           "INSPECT_ARCHITECTURE", "SEARCH_SEMANTIC", "COMPUTER_STOP",
                           "COMPUTER_APPROVE_APP", "COMPUTER_REVOKE_APP"):
                negative = f"RELAI_INSTALLED_DEB_{marker}_OWNER_LOSS=same-app authenticated denied restored"
                self.assertEqual(section.count(negative), 1, (lifecycle, marker))
            for marker in ("GOAL_PAUSE", "GOAL_STOP", "GOAL_RESUME", "GOAL_UPDATE", "PROCESS_STOP",
                           "WORK_FINISH", "WORK_COMPLETE", "BEGIN"):
                negative = f"RELAI_INSTALLED_DEB_{marker}_OWNER_LOSS=same-app authenticated denied unchanged restored"
                self.assertEqual(section.count(negative), 1, (lifecycle, marker))
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_WORK_CANCEL_OWNER_LOSS="
                                           "same-app authenticated denied unchanged-plan"), 1, lifecycle)
            self.assertEqual(section.count("RELAI_INSTALLED_DEB_DRAFT_PR_OWNER_LOSS="
                                           "same-app authenticated denied restored local-only"), 1, lifecycle)
            for marker, result in (("EDIT", "unchanged"), ("UI_STOP", "restored reaped"),
                                   ("UI_VIEWPORT", "restored measured"), ("UI_SNAPSHOT", "restored observed"),
                                   ("UI_RELOAD", "restored refreshed"), ("UI_SCREENSHOT", "restored captured"),
                                   ("UI_NAVIGATE", "restored redirected"), ("UI_START", "restored launched"),
                                   ("UI_INTERACT", "restored disclosure"),
                                   ("UI_CONSOLE", "restored bounded-tail cleared-empty"),
                                   ("UI_NETWORK", "restored redacted cleared"),
                                   ("BROWSER_TABS", "restored closed")):
                negative = f"RELAI_INSTALLED_DEB_{marker}_OWNER_LOSS=same-app authenticated denied {result}"
                self.assertEqual(section.count(negative), 1, (lifecycle, marker))
        # Pin each new installed owner and its independent refusal probes to
        # the same implementation closure, not the optional npm role.
        selected_owners = {
            "relai_work:goal_pause": ("goalPause", "live_read/goal_status"),
            "relai_computer:status": ("computerStatus", "installed_action_protocol/computer_status"),
            "relai_work:context": ("workContext", "live_read/context"),
            "relai_inspect:symbol": ("inspectSymbol", "installed_action_protocol/inspect_symbol"),
            "relai_process:write": ("processWrite", "process_list/write"),
            "relai_work:goal_stop": ("goalStop", "live_read/goal_status"),
            "relai_work:stop": ("workStop", "work_stop"),
            "relai_inspect:hover": ("inspectHover", "installed_action_protocol/inspect_hover"),
            "relai_inspect:references": ("inspectReferences", "installed_action_protocol/inspect_references"),
            "relai_work:goal_resume": ("goalResume", "live_read/goal_status"),
            "relai_inspect:definition": ("inspectDefinition", "installed_action_protocol/inspect_hover"),
            "relai_work:goal_update": ("goalUpdate", "live_read/goal_status"),
            "relai_inspect:implementation": ("inspectImplementation", "installed_action_protocol/inspect_hover"),
            "relai_work:cancel": ("workCancel", "work_cancel"),
            "relai_publish:draft_pr": ("draftPr", "live_read/checkpoint/draft_pr"),
            "relai_browser:status": ("browserStatus", "installed_action_protocol/browser_status"),
            "relai_process:stop": ("processStop", "process_list/stop"),
            "relai_inspect:impact": ("inspectImpact", "installed_action_protocol/inspect_impact"),
            "relai_inspect:related": ("inspectRelated", "installed_action_protocol/inspect_related"),
            "relai_inspect:trace": ("inspectTrace", "installed_action_protocol/inspect_trace"),
            "relai_inspect:audit": ("inspectAudit", "installed_action_protocol/inspect_audit"),
            "relai_inspect:architecture": ("inspectArchitecture", "installed_action_protocol/inspect_architecture"),
            "relai_search:semantic": ("semanticSearch", "installed_action_protocol/search_semantic"),
        }
        work_owners = {
            "relai_work:begin": ("workBegin", "Begin", 448, 449),
            "relai_work:finish": ("workFinish", "Finish", 356, 358),
            "relai_work:complete": ("workComplete", "Finish", 357, 359),
        }
        self.assertEqual(set(previous["boundedCurrentRustWitnesses"]) - current.keys(), set())
        self.assertEqual(set(current) - previous["boundedCurrentRustWitnesses"].keys(),
                         {"relai_desktop:launch_application"})
        self.assertEqual(previous["boundedPriorOnlyWitnesses"], [])
        new_edit = ("src/bridge/editOwner.js", "src/mcp/installedEdit.js", "live_read/edit",
                    b"export { executeEdit } from '../mcp/installedEdit.js';\n")
        new_computer = ("src/computer/statusOwner.js", "src/mcp/installedComputerStatus.js",
                        "installed_action_protocol/computer_status",
                        b"export { computerStatus, computerStop, computerApp } from '../mcp/installedComputerStatus.js';\n"
                        b"export async function renderComputerStatus() { throw new Error('LEGACY_COMPUTER_STATUS_OWNER_REMOVED'); }\n")
        new_ui = ("src/computer/uiStopOwner.js", "src/mcp/installedUiStop.js", "installed_action_protocol/ui_stop",
                  b"export { uiConsole, uiInteract, uiNavigate, uiNetwork, uiReload, uiScreenshot, uiSnapshot, uiStart, uiStop, uiViewport } from '../mcp/installedUiStop.js';\n")
        new_tabs = ("src/browser/tabsOwner.js", "src/mcp/installedBrowserTabs.js",
                    "installed_action_protocol/browser_status",
                    b"export { browserTabs } from '../mcp/installedBrowserTabs.js';\n")
        fresh_owners = {
            "relai_browser:tabs": (new_tabs, "browserTabs", 642, {"wrongWorkDenied": 641,
                "ephemeralBrowserStartProbe": 644, "openSecondTabProbe": 645, "browserStopProbe": 646,
                "twoOrderedOwnedTabs": True, "exactActiveTab": True, "noExtraNavigation": True,
                "closedSameSession": True}),
            "relai_edit:default": (new_edit, "edit", 509, {"unauthenticatedDenied": 508,
                "exactWorkEditProbes": [162, 485], "unchangedOnDenied": True}),
            "relai_computer:stop": (new_computer, "computerStop", 519, {
                "unauthenticatedDenied": 518, "inactiveStopProbe": 510, "deviceAcquired": False}),
            "relai_computer:approve_app": (new_computer, "computerApproveApp", 534, {
                "unauthenticatedDenied": 532, "inertSessionMemberProbe": 530, "approvalTier": "full",
                "sessionOnly": True, "deviceAcquired": False}),
            "relai_computer:revoke_app": (new_computer, "computerRevokeApp", 535, {
                "unauthenticatedDenied": 533, "inertSessionMemberIssuer": 530, "sameMemberRemoved": True,
                "sessionOnly": True, "deviceAcquired": False}),
            "relai_ui:stop": (new_ui, "uiStop", 529, {"unauthenticatedDenied": 528,
                "wrongWorkDenied": 523, "absentAfterStopProbe": 524,
                "ownedUiIssuer": 521, "browserAndTemporaryProfileReaped": True}),
            "relai_ui:viewport": (new_ui, "uiViewport", 559, {"wrongWorkDenied": 558, "ownedUiIssuer": 521,
                "confirmedViewport": {"width": 901, "height": 733}, "sameOwnedUiSession": True}),
            "relai_ui:snapshot": (new_ui, "uiSnapshot", 579, {"wrongWorkDenied": 578, "ownedUiIssuer": 521,
                "snapshotAfterViewportProbe": 550, "documentVisits": 1, "truncated": False,
                "sameOwnedUiSession": True}),
            "relai_ui:reload": (new_ui, "uiReload", 589, {"wrongWorkDenied": 588, "ownedUiIssuer": 521,
                "snapshotBeforeReloadProbe": 570, "documentVisitsBefore": 1, "documentVisitsAfter": 2,
                "sameOwnedUiSession": True, "statusCode": 200}),
            "relai_ui:screenshot": (new_ui, "uiScreenshot", 599, {"wrongWorkDenied": 598, "ownedUiIssuer": 521,
                "reloadBeforeScreenshotProbe": 580, "documentVisits": 2, "sameOwnedUiSession": True,
                "fullPage": True, "imageMimeType": "image/png", "mcpImageCount": 1,
                "imageWidth": 901, "minimumImageHeight": 860}),
            "relai_ui:navigate": (new_ui, "uiNavigate", 609, {"wrongWorkDenied": 608, "ownedUiIssuer": 521,
                "screenshotBeforeNavigateProbe": 590, "sameOwnedUiSession": True,
                "navigationVisits": ["redirect", "document"], "statusCode": 200,
                "redactedQuery": True, "deniedNavigationVisits": 0}),
            "relai_ui:start": (new_ui, "uiStart", 611, {"ownedUiIssuer": 521, "unauthenticatedDenied": 610,
                "oneOwnedChromeChild": True, "privateTemporaryProfile": True, "requestBoundLaunchWitness": True,
                "documentVisits": 1, "statusCode": 200, "stopAndReapProbe": 520, "unchangedGuestsOnDenial": True}),
            "relai_ui:interact": (new_ui, "uiInteract", 629, {"wrongWorkDenied": 628, "ownedUiIssuer": 521,
                "snapshotAfterInteractProbe": 570, "sameOwnedUiSession": True, "confirmedDisclosure": True,
                "compactInputEchoesOmitted": True, "deniedNavigationVisits": 0}),
            "relai_ui:network": (new_ui, "uiNetwork", 639, {"wrongWorkDenied": 638, "ownedUiIssuer": 521,
                "readAndClearProbe": 630, "emptyReadbackProbe": 631, "redactedLocalError": True,
                "clearedWholeBuffer": True, "compactEmptyArrayOmitted": True}),
            "relai_ui:console": (new_ui, "uiConsole", 637, {"ownedUiIssuer": 521, "navigateBeforeConsoleProbe": 600,
                "readAndClearProbe": 632, "emptyReadbackProbe": 633, "unauthenticatedDenied": 635,
                "wrongWorkDenied": 636, "sameOwnedUiSession": True, "exactBoundedTail": True,
                "clearedWholeBuffer": True, "compactEmptyArrayOmitted": True,
                "exactTailEntryOrdinals": [300, 301], "emptyCount": 0, "emptyCleared": False, "redactedQuery": True}),
        }
        self.assertEqual(linked["candidateCommit"], "2066f3bf63e5bddf1033fca0c52de9a106b8d4d4")
        self.assertEqual((linked["runId"], linked["jobId"]), (50802963370, 156781484060))
        self.assertEqual(linked["runNumber"], 306)
        self.assertEqual(linked["terminalRunConclusion"], "success")
        self.assertEqual({step["number"] for step in linked["successfulSteps"] if step["conclusion"] == "success"},
                         {6, 7, 8, 9, 10, 11, 12, 13})
        clean = linked["noSdkRuntime"]
        self.assertEqual(clean["jobStep"], 13)
        self.assertRegex(clean["candidateArchiveSha256"], module.SHA)
        self.assertNotEqual(clean["candidateArchiveSha256"], linked["releaseArtifactSha256"])
        self.assertIn("RELAI_DEB_CLEAN_RUNTIME=metadata-only+explicit-read,healthy-project,normal-close,owned-drain "
                      f"archive={clean['candidateArchiveSha256']}", clean["measurements"])
        npm = receipt(linked["separateNpmReceiptSha256"])
        self.assertEqual(npm["candidateCommit"], linked["candidateCommit"])
        self.assertEqual(npm["terminalRunConclusion"], "success")
        self.assertEqual((npm["runId"], npm["jobId"], npm["officialArtifactId"]), (50802963275, 156781483581, 17440431462))
        self.assertEqual(npm["runNumber"], 338)
        self.assertRegex(npm["artifactZipSha256"], module.SHA)
        self.assertRegex(npm["tgzSha256"], module.SHA)
        self.assertRegex(npm["acceptanceJsonSha256"], module.SHA)
        self.assertNotEqual(npm["tgzSha256"], linked["releaseArtifactSha256"])
        self.assertRegex(npm["canonicalExecutable"]["sha256"], module.SHA)
        self.assertNotEqual(npm["canonicalExecutable"]["sha256"], linked["linuxServiceSha256"])
        self.assertEqual(npm["handler"], "rust")
        self.assertIs(npm["usedLegacyFallback"], False)
        self.assertEqual(npm["distinctUuidV4Dispatches"], 443)
        self.assertEqual(npm["toolsCallCounts"], {"stdio": 235, "streamable-http": 206})
        self.assertEqual(npm["resourceReadCounts"], {"stdio": 1, "streamable-http": 1})
        self.assertEqual(npm["retainedChecksResultFrames"], {"stdio": 1, "streamable-http": 0})
        self.assertEqual(set(npm["bindingCounts"]), {"stdio", "streamable-http"})
        self.assertEqual(npm["uiNavigate"], {
            transport: {"canonicalUnavailable": True, "wrongWorkspaceDenied": True,
                        "confirmedRedirect": True, "redactedQuery": True,
                        "workAfterRestart": transport == "streamable-http"}
            for transport in ("stdio", "streamable-http")
        })
        for owner, facts in (
            ("uiStart", {"verifiedOwnedStarts": 2, "withheldProspectiveScope": True}),
            ("uiInteract", {"wrongWorkspaceDenied": True, "confirmedDisclosure": True}),
            ("uiConsole", {"wrongWorkspaceDenied": True, "exactBoundedTail": True, "clearedWholeBuffer": True}),
            ("uiNetwork", {"wrongWorkspaceDenied": True, "redactedLocalError": True, "clearedWholeBuffer": True}),
        ):
            self.assertEqual(npm[owner], {
                transport: {**facts, "canonicalUnavailable": True, "workAfterRestart": transport == "streamable-http"}
                for transport in ("stdio", "streamable-http")})
        self.assertEqual(npm["browserTabs"], {
            transport: {"twoOwnedTabs": True, "wrongWorkspaceDenied": True, "canonicalWithheld": True, "closed": True}
            for transport in ("stdio", "streamable-http")
        })
        for transport, calls in npm["bindingCounts"].items():
            # These desktop actions own only the app-owned Linux Debian HTTP role.
            self.assertEqual(set(calls), set(expected) - {"relai_desktop:open_uri", "relai_desktop:reveal_path", "relai_desktop:open_path", "relai_desktop:launch_application"})
            self.assertEqual(sum(calls.values()), npm["toolsCallCounts"][transport])
            self.assertEqual(calls["relai_publish:push"], 3)
            self.assertEqual(calls["relai_computer:displays"], 2)
            self.assertEqual(calls["relai_computer:batch"], 2)
            self.assertEqual(npm["computerBatch"][transport], {
                "stopOnError": True, "nestedDisplays": True, "canonicalWithheld": True,
                "unapprovedAppDenied": True, "wrongWorkScopeDenied": True,
                "publicBatchDispatches": 2, "sharedDisplaysTestBatchFrames": 2,
                "independentDisplaysDispatches": 2})
            self.assertEqual(calls["relai_ui:network"], 2)
            self.assertEqual(calls["relai_browser:close_tab"], 2)
            self.assertEqual(calls["relai_browser:navigate"], 1)
            self.assertEqual(calls["relai_browser:handoff"], 2)
            self.assertEqual(calls["relai_browser:open_tab"], 2)
            self.assertEqual(calls["relai_browser:snapshot"], 2)
            self.assertEqual(calls["relai_browser:resume"], 1)
            self.assertEqual(calls["relai_browser:stop"], 1)
            self.assertEqual(calls["relai_browser:start"], 3)
            self.assertEqual(calls["relai_browser:download"], 1)
            self.assertEqual(calls["relai_browser:upload"], 1)
            self.assertEqual(calls["relai_browser:screenshot"], 2)
            self.assertEqual(calls["relai_browser:tabs"], 7)
            self.assertEqual(calls["relai_browser:interact"], 3)
            self.assertEqual(npm["browserInteract"][transport], {
                "publicInteractDispatches": 3, "survivalWitness": "same-peer-public-tabs-before-after",
                "exactlyOneClick": True, "sameTab": True, "canonicalWithheld": True,
                "foreignWorkDenied": True, "userControlDenied": True,
                "finiteHelperAvailable": True, "ordinaryShutdownReaped": True})
            self.assertEqual(npm["browserScreenshot"][transport], {
                "workBound": True, "viewportPng": True, "fullPagePng": True, "userControlDenied": True,
                "foreignWorkDenied": True, "canonicalWithheld": True, "publicScreenshotDispatches": 2})
            self.assertEqual(npm["browserCloseTab"][transport]["survivalWitness"], "same-peer-public-tabs-before-after")
            self.assertEqual(npm["browserUpload"][transport], {
                "workBound": True, "lateReadStable": True, "foreignWorkDenied": True,
                "canonicalWithheld": True, "stagingReleasedAfterContext": True, "publicUploadDispatches": 1})
            self.assertEqual(npm["browserDownload"][transport], {
                "generatedFile": True, "oneFetch": True, "noStagingFiles": True, "workBound": True,
                "foreignWorkDenied": True, "canonicalWithheld": True, "withheldSameTabObserved": True,
                "publicDownloadDispatches": 1})
            self.assertEqual(npm["browserStart"][transport], {
                "workBound": True, "launched": True, "reused": True,
                "syntheticCookieRetained": True, "canonicalWithheld": True,
                "publicStartDispatches": 2, "separateCloseTabIssuerDispatches": 1})
            self.assertEqual(calls["relai_work:result"], 2 + npm["retainedChecksResultFrames"][transport])
            self.assertEqual(npm["browserResume"][transport]["ownerLoss"], {
                "canonicalWithheld": True, "withheldRetainedUserGate": True,
                "separatePeer": True, "ordinaryShutdownReaped": True})
            self.assertTrue(npm["browserStop"][transport]["ownedProcessReaped"])
            self.assertTrue(npm["browserStop"][transport]["ordinaryShutdownReaped"])
            self.assertTrue(npm["browserStop"][transport]["canonicalWithheld"])
            self.assertEqual(npm["browserOpenTab"][transport], {
                "canonicalWithheld": True, "noDeniedNavigation": True,
                "ownedRedirect": True, "protectedPageObserved": True, "wrongWorkDenied": True})
            self.assertEqual(npm["browserSnapshot"][transport], {
                "canonicalWithheld": True, "foreignWorkDenied": True,
                "layoutUtf16Cap": True, "semanticProjection": True, "workBound": True})
            self.assertEqual(npm["browserNavigate"][transport], {
                "sameTab": True, "redirected": True, "redactedQuery": True, "wrongWorkspaceDenied": True,
                "canonicalWithheld": True, "noDeniedNavigation": True})
            self.assertEqual(npm["browserHandoff"][transport], {
                "sameTabUserGate": True, "explicitRelease": True, "wrongWorkDenied": True,
                "canonicalWithheld": True, "noDeniedControlChange": True})
            self.assertEqual(npm["browserCloseTab"][transport], {
                "wrongWorkspaceDenied": True, "canonicalWithheld": True, "withheldTargetAlive": True,
                "survivorConfirmed": True, "finalCloseAndNoTabDenial": True,
                "survivalWitness": "same-peer-public-tabs-before-after"})
            self.assertTrue(npm["newBindings"][transport]["push"]["ownerWithheld"])
            self.assertTrue(npm["newBindings"][transport]["computerDisplays"]["canonicalWithheld"])
            for binding in fresh_owners:
                count = {"relai_edit:default": 9 if transport == "stdio" else 5,
                         "relai_ui:start": 2, "relai_ui:console": 2, "relai_ui:network": 2, "relai_browser:tabs": 7}.get(binding, 1)
                self.assertEqual(calls[binding], count, (transport, binding))
        for entry in entries:
            for action, owner, wrong, withheld in (
                ("navigate", "browserNavigate", 688, 689),
                ("handoff", "browserHandoff", 721, 722),
            ):
                if entry["binding"] == "relai_browser:" + action:
                    route = receipt(entry["receiptSha256"])
                    self.assertEqual(route["wrongWorkDenied"], wrong)
                    self.assertEqual(route["sameAppOwnerWithheld"], {owner: withheld})
                    self.assertEqual(route["selectedBridgeSha256"],
                                     npm["selectedBridgeSha256"]["src/browser/" + action + "Owner.js"])
                    self.assertNotIn(wrong, {probe for probe, _ in pairs})
                    self.assertNotIn(withheld, {probe for probe, _ in pairs})
            for action, role, owner, wrong, withheld, properties in (
                ("open_tab", "browserOpenTab", "openTab", 666, 667,
                 ("ownedRedirect", "protectedPageObserved", "noDeniedNavigation")),
                ("snapshot", "browserSnapshot", "snapshot", 718, 719,
                 ("semanticProjection", "layoutUtf16Cap", "workBound")),
            ):
                if entry["binding"] != "relai_browser:" + action:
                    continue
                route = receipt(entry["receiptSha256"])
                owner_path = f"src/browser/{owner}Owner.js"
                adapter_class = role[0].upper() + role[1:]
                adapter_path = f"src/mcp/installed{adapter_class}.js"
                self.assertEqual(route["replacedWithDirectExports"], [owner_path])
                self.assertEqual(route["selectedAdapter"], adapter_path)
                owner_bytes = f"export {{ {role} }} from '../mcp/installed{adapter_class}.js';\n".encode()
                self.assertEqual(route["selectedBridgeSha256"], module.sha256(owner_bytes).hexdigest())
                self.assertEqual(route["selectedBridgeSha256"], npm["selectedBridgeSha256"][owner_path])
                self.assertEqual(route["separateNpmReceiptSha256"], linked["separateNpmReceiptSha256"])
                self.assertEqual(route["wrongWorkDenied"], wrong)
                self.assertEqual(route["sameAppOwnerWithheld"], {role: withheld})
                self.assertTrue(all(route[k] is True for k in properties))
                self.assertNotIn(wrong, {probe for probe, _ in pairs})
                self.assertNotIn(withheld, {probe for probe, _ in pairs})
                closure = receipt(route["canonicalClosureSha256"])
                self.assertIn(f"crates/relai-mcp/src/installed_action_protocol/browser_{action}.rs",
                              closure["inputsSha256"])
            if entry["binding"] == "relai_browser:close_tab":
                close = receipt(entry["receiptSha256"])
                self.assertEqual(close["wrongWorkDenied"], 669)
                self.assertEqual(close["sameAppOwnerWithheld"], {"browserCloseTab": 670})
                self.assertTrue(close["survivorConfirmed"])
                self.assertEqual(close["selectedBridgeSha256"], npm["selectedBridgeSha256"]["src/browser/closeTabOwner.js"])
            for action, probe, wrong, masked, files in (
                ("resume", 677, 678, 679, ("browser_resume.rs",)),
                ("stop", 646, 647, 648, ("browser_status.rs", "ui_stop.rs")),
            ):
                if entry["binding"] != "relai_browser:" + action:
                    continue
                route = receipt(entry["receiptSha256"])
                key = action.title()
                owner = f"src/browser/{action}Owner.js"
                self.assertEqual(route["replacedWithDirectExports"], [owner])
                self.assertEqual(route["selectedAdapter"], f"src/mcp/installedBrowser{key}.js")
                self.assertEqual(route["selectedBridgeSha256"], npm["selectedBridgeSha256"][owner])
                self.assertEqual(route["separateNpmReceiptSha256"], linked["separateNpmReceiptSha256"])
                probes = [probe] if action == "resume" else [probe, 703]
                self.assertEqual(route["lifecycleProbes"], {"fresh": probes, "upgrade": probes})
                if action == "stop":
                    self.assertEqual(route["persistentStartCleanupProbe"], 703)
                self.assertEqual(route["wrongWorkDenied"], wrong)
                self.assertEqual(route["sameAppOwnerWithheld"], {"browser" + key: masked})
                self.assertEqual(route["ownedBrowserIssuer"], 644)
                self.assertTrue({wrong, masked}.isdisjoint(p for p, _ in pairs))
                if action == "resume":
                    self.assertEqual(route["heldSnapshotProbes"], [681, 683])
                    self.assertEqual(route["samePeerPublicTabsWitnesses"], [640, 727])
                    self.assertNotIn("stockScreenshotWitnesses", route)
                else:
                    self.assertTrue(route["ownedProcessReaped"] and route["ownedProfileReaped"])
                bound = receipt(route["canonicalClosureSha256"])
                for path in files:
                    self.assertIn("crates/relai-mcp/src/installed_action_protocol/" + path, bound["inputsSha256"])
            if entry["binding"] == "relai_browser:start":
                route = receipt(entry["receiptSha256"])
                owner = "src/browser/startOwner.js"
                self.assertEqual(route["replacedWithDirectExports"], [owner])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedBrowserStart.js")
                self.assertEqual(route["selectedBridgeSha256"], npm["selectedBridgeSha256"][owner])
                self.assertEqual(route["separateNpmReceiptSha256"], linked["separateNpmReceiptSha256"])
                self.assertEqual(route["lifecycleProbes"], {"fresh": [644, 700, 701], "upgrade": [644, 700, 701]})
                self.assertEqual(route["persistentStartAndReuseProbes"], [700, 701])
                self.assertEqual(route["persistentStopProbe"], 703)
                self.assertEqual(route["authenticatedHeadedChromeIssuer"], 644)
                self.assertIs(route["syntheticCookieRetained"], True)
                self.assertIs(route["sameAppWithheldLeftNoLaunch"], True)
                self.assertEqual(route["sameAppOwnerWithheld"], {"browserStart": 709})
                self.assertNotIn(709, {probe for probe, _ in pairs})
                bound = receipt(route["canonicalClosureSha256"])
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/browser_start.rs", bound["inputsSha256"])
            if entry["binding"] == "relai_browser:download":
                route = receipt(entry["receiptSha256"])
                owner = "src/browser/downloadOwner.js"
                self.assertEqual(route["replacedWithDirectExports"], [owner])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedBrowserDownload.js")
                self.assertEqual(route["selectedBridgeSha256"], npm["selectedBridgeSha256"][owner])
                self.assertEqual(route["separateNpmReceiptSha256"], linked["separateNpmReceiptSha256"])
                self.assertEqual(route["lifecycleProbes"], {"fresh": [770], "upgrade": [770]})
                self.assertEqual(route["ownedBrowserIssuer"], 644)
                self.assertEqual(route["sameTabNavigationProbe"], 680)
                self.assertEqual(route["explicitResumeProbe"], 677)
                self.assertEqual(route["samePeerPublicTabsWitnesses"], [640, 727])
                self.assertNotIn("stockScreenshotWitness", route)
                self.assertEqual(route["browserStopProbe"], 646)
                self.assertEqual(route["wrongWorkDenied"], 778)
                self.assertEqual(route["sameAppOwnerWithheld"], {"browserDownload": 779})
                self.assertTrue({778, 779}.isdisjoint(probe for probe, _ in pairs))
                self.assertTrue(route["generatedFile"] and route["oneFetch"] and route["noStagingFiles"])
                bound = receipt(route["canonicalClosureSha256"])
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/browser_download.rs", bound["inputsSha256"])
            if entry["binding"] == "relai_computer:batch":
                route = receipt(entry["receiptSha256"])
                owner = "src/computer/batchOwner.js"
                self.assertEqual(route["replacedWithDirectExports"], [owner])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedComputerBatch.js")
                self.assertEqual(route["selectedBridgeSha256"], npm["selectedBridgeSha256"][owner])
                self.assertEqual(route["separateNpmReceiptSha256"], linked["separateNpmReceiptSha256"])
                self.assertEqual(route["lifecycleProbes"], {"fresh": [661, 780], "upgrade": [661, 780]})
                self.assertEqual(route["nestedDisplaysProbe"], 661)
                self.assertEqual(route["stopOnErrorProbe"], 780)
                self.assertEqual(route["sharedDisplaysDenials"], {"badBearer": 662, "unapprovedApp": 663,
                                                                   "directOwnerWithheld": 664})
                self.assertEqual(route["sameAppOwnerWithheld"], {"computerBatch": 665})
                self.assertEqual(route["sharedOwnerLossMarker"],
                                 "RELAI_INSTALLED_DEB_DISPLAYS_OWNER_LOSS=same-app direct-and-batch denied no-metadata")
                self.assertTrue({662, 663, 664, 665}.isdisjoint(probe for probe, _ in pairs))
                bound = receipt(route["canonicalClosureSha256"])
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/computer_batch.rs", bound["inputsSha256"])
            if entry["binding"] == "relai_browser:upload":
                route = receipt(entry["receiptSha256"])
                owner = "src/browser/uploadOwner.js"
                self.assertEqual(route["replacedWithDirectExports"], [owner])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedBrowserUpload.js")
                self.assertEqual(route["selectedBridgeSha256"], npm["selectedBridgeSha256"][owner])
                self.assertEqual(route["separateNpmReceiptSha256"], linked["separateNpmReceiptSha256"])
                self.assertEqual(route["lifecycleProbes"], {"fresh": [760], "upgrade": [760]})
                self.assertEqual(route["afterBrowserDownloadProbe"], 770)
                self.assertEqual(route["browserStopProbe"], 646)
                self.assertEqual(route["canonicalInteractLateReadProbes"], [766, 767])
                self.assertEqual(route["wrongWorkDenied"], 768)
                self.assertEqual(route["sameAppOwnerWithheld"], {"browserUpload": 769})
                self.assertTrue({768, 769}.isdisjoint(probe for probe, _ in pairs))
                self.assertTrue(route["lateReadStable"] and route["stagingReleasedAfterContext"])
                bound = receipt(route["canonicalClosureSha256"])
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/browser_upload.rs", bound["inputsSha256"])
            if entry["binding"] == "relai_browser:screenshot":
                route = receipt(entry["receiptSha256"])
                owner = "src/browser/screenshotOwner.js"
                self.assertEqual(route["replacedWithDirectExports"], [owner])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedBrowserScreenshot.js")
                self.assertEqual(route["selectedBridgeSha256"], npm["selectedBridgeSha256"][owner])
                self.assertEqual(route["separateNpmReceiptSha256"], linked["separateNpmReceiptSha256"])
                self.assertEqual(route["lifecycleProbes"], {"fresh": [690, 691], "upgrade": [690, 691]})
                self.assertEqual(route["viewportCapture"], {"probe": 690, "dimensions": [1440, 900], "activeTabOnly": True})
                self.assertEqual(route["fullPageCapture"], {"probe": 691, "dimensions": [1536, 1536], "explicitTab": True})
                self.assertEqual(route["samePeerPublicTabsWitnesses"], [640, 727])
                self.assertEqual(route["interactWaitUserControlDenied"], 696)
                self.assertEqual(route["userControlDenied"], 697)
                self.assertEqual(route["wrongWorkDenied"], 698)
                self.assertEqual(route["sameAppOwnerWithheld"], {"browserScreenshot": 699})
                self.assertTrue({696, 697, 698, 699, 723, 726}.isdisjoint(probe for probe, _ in pairs))
                self.assertTrue(route["noDeniedPixelsOrMetadata"])
                bound = receipt(route["canonicalClosureSha256"])
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/browser_screenshot.rs", bound["inputsSha256"])
            if entry["binding"] == "relai_browser:interact":
                route = receipt(entry["receiptSha256"])
                owner = "src/browser/interactOwner.js"
                self.assertEqual(route["replacedWithDirectExports"], [owner])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedBrowserInteract.js")
                self.assertEqual(route["selectedBridgeSha256"], npm["selectedBridgeSha256"][owner])
                self.assertEqual(route["separateNpmReceiptSha256"], linked["separateNpmReceiptSha256"])
                self.assertEqual(route["lifecycleProbes"], {"fresh": [766, 767], "upgrade": [766, 767]})
                self.assertEqual(route["samePeerPublicTabsWitnesses"], [640, 727])
                self.assertEqual(route["wrongWorkDenied"], 672)
                self.assertEqual(route["userControlDenied"], 674)
                self.assertEqual(route["sameAppOwnerWithheld"], {"browserInteractClick": 673, "browserInteractWait": 675})
                self.assertTrue({672, 673, 674, 675}.isdisjoint(probe for probe, _ in pairs))
                self.assertTrue(route["exactlyOneClick"] and route["noDeniedPageMetadataOrEffect"])
                bound = receipt(route["canonicalClosureSha256"])
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/browser_interact.rs", bound["inputsSha256"])
            if entry["binding"] == "relai_desktop:open_uri":
                route = receipt(entry["receiptSha256"])
                self.assertEqual(entry["gate"], "installed-deb-production-desktop-open-uri")
                self.assertEqual(current[entry["binding"]], [
                    "installed-deb-fresh-desktop-open-uri-811", "installed-deb-upgrade-desktop-open-uri-811"
                ])
                self.assertEqual(route["retiredFiles"], ["src/desktop/legacyOpenUri.js"])
                self.assertEqual(route["replacedWithDirectExports"], ["src/desktop/openUriOwner.js"])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedDesktopOpenUri.js")
                bridge = b"export { openDesktopUri } from '../mcp/installedDesktopOpenUri.js';\n"
                self.assertEqual(route["selectedBridgeSha256"], module.sha256(bridge).hexdigest())
                self.assertEqual(route["selectedAdapterSha256"],
                                 "56efb585b0cad4015a0f4a43a2201f9cbd62160be874890691ff072e0366c144")
                self.assertEqual(route["workInferredProbe"], 812)
                self.assertEqual(route["unauthenticatedDenied"], 815)
                self.assertEqual(route["wrongBearerDenied"], 816)
                self.assertEqual(route["invalidSchemeDenied"], [817, 819])
                self.assertEqual(route["sameAppOwnerWithheld"], {"desktopOpenUri": 818})
                self.assertIs(route["noDeniedReceiptOrEffect"], True)
                self.assertTrue({815, 816, 817, 818, 819}.isdisjoint(probe for probe, _ in pairs))
                self.assertNotIn("separateNpmReceiptSha256", route)
                bound = receipt(route["canonicalClosureSha256"])
                for source in ("open_uri.rs", "open_uri_launcher.rs"):
                    self.assertIn("crates/relai-mcp/src/installed_action_protocol/" + source, bound["inputsSha256"])
            if entry["binding"] == "relai_desktop:reveal_path":
                route = receipt(entry["receiptSha256"])
                self.assertEqual(entry["gate"], "installed-deb-production-desktop-reveal")
                self.assertEqual(current[entry["binding"]], [
                    "installed-deb-fresh-desktop-reveal-804", "installed-deb-upgrade-desktop-reveal-804"
                ])
                self.assertEqual(route["retiredFiles"], ["src/desktop/legacyRevealPath.js"])
                self.assertEqual(route["replacedWithDirectExports"], ["src/desktop/revealPathOwner.js"])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedDesktopReveal.js")
                bridge = b"export { revealDesktopPath } from '../mcp/installedDesktopReveal.js';\n"
                self.assertEqual(route["selectedBridgeSha256"], module.sha256(bridge).hexdigest())
                self.assertEqual(route["selectedAdapterSha256"],
                                 "a65c11ebc2fcd3124b3862b867d7330830dd20f598881c9cb20f1400492ee752")
                self.assertEqual(route["fileManagerFallbackProbe"], 804)
                self.assertEqual(route["portalHeldDescriptorProbe"], 805)
                self.assertEqual(route["workInferredProbe"], 805)
                self.assertEqual(route["unauthenticatedDenied"], 806)
                self.assertEqual(route["outwardPathDenied"], [807, 809])
                self.assertEqual(route["sameAppOwnerWithheld"], {"desktopReveal": 808})
                self.assertEqual(route["wrongBearerDenied"], 810)
                self.assertIs(route["noDeniedReceiptOrEffect"], True)
                self.assertTrue({806, 807, 808, 809, 810}.isdisjoint(probe for probe, _ in pairs))
                self.assertNotIn("separateNpmReceiptSha256", route)
                bound = receipt(route["canonicalClosureSha256"])
                for source in ("reveal.rs", "reveal_file_manager.rs"):
                    self.assertIn("crates/relai-mcp/src/installed_action_protocol/" + source, bound["inputsSha256"])
            if entry["binding"] == "relai_desktop:open_path":
                route = receipt(entry["receiptSha256"])
                self.assertEqual(entry["gate"], "installed-deb-production-desktop-open-path")
                self.assertEqual(current[entry["binding"]], [
                    "installed-deb-fresh-desktop-open-path-821", "installed-deb-upgrade-desktop-open-path-821"
                ])
                self.assertEqual(route["retiredFiles"], ["src/desktop/legacyOpenPath.js"])
                self.assertEqual(route["replacedWithDirectExports"], ["src/desktop/openPathOwner.js"])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedDesktopReveal.js")
                bridge = b"export { openDesktopPath } from '../mcp/installedDesktopReveal.js';\n"
                self.assertEqual(route["selectedBridgeSha256"], module.sha256(bridge).hexdigest())
                self.assertEqual(route["selectedAdapterSha256"], "a65c11ebc2fcd3124b3862b867d7330830dd20f598881c9cb20f1400492ee752")
                self.assertEqual([route["workInferredProbe"], route["originalLogicalFileProbe"], route["independentDirectoryProbe"]],
                                 [821, 821, 822])
                self.assertEqual([route["unauthenticatedDenied"], route["wrongBearerDenied"]], [823, 824])
                self.assertEqual(route["outwardPathDenied"], [825])
                self.assertEqual(route["sameAppOwnerWithheld"], {"desktopOpenPath": 826})
                self.assertIs(route["noDeniedReceiptOrEffect"], True)
                self.assertNotIn("separateNpmReceiptSha256", route)
                self.assertTrue({823, 824, 825, 826}.isdisjoint(probe for probe, _ in pairs))
                self.assertEqual(route["acknowledgement"], "stock-system-association-helper-started")
                bound = receipt(route["canonicalClosureSha256"])
                for source in ("reveal.rs", "open_uri_launcher.rs"):
                    self.assertIn("crates/relai-mcp/src/installed_action_protocol/" + source, bound["inputsSha256"])
            if entry["binding"] == "relai_desktop:launch_application":
                route = receipt(entry["receiptSha256"])
                self.assertEqual(entry["gate"], "installed-deb-production-desktop-launch-application")
                self.assertEqual(current[entry["binding"]], [
                    "installed-deb-fresh-desktop-launch-application-831",
                    "installed-deb-upgrade-desktop-launch-application-831"
                ])
                self.assertEqual(route["retiredFiles"], ["src/desktop/legacyLaunchApplication.js"])
                self.assertEqual(route["replacedWithDirectExports"], ["src/desktop/launchApplicationOwner.js"])
                self.assertEqual(route["selectedAdapter"], "src/mcp/installedDesktopOpenUri.js")
                bridge = b"export { launchDesktopApplication } from '../mcp/installedDesktopOpenUri.js';\n"
                self.assertEqual(route["selectedBridgeSha256"], module.sha256(bridge).hexdigest())
                self.assertEqual(route["selectedAdapterSha256"], "56efb585b0cad4015a0f4a43a2201f9cbd62160be874890691ff072e0366c144")
                self.assertEqual([route["workInferredProbe"], route["bareDesktopIdProbe"],
                                  route["independentSuffixedDesktopIdProbe"]], [831, 831, 832])
                self.assertEqual([route["unauthenticatedDenied"], route["wrongBearerDenied"]], [833, 834])
                self.assertEqual(route["invalidApplicationDenied"], [835, 836])
                self.assertEqual(route["sameAppOwnerWithheld"], {"desktopLaunchApplication": 837})
                self.assertEqual(route["unregisteredApplicationDenied"], 838)
                self.assertIs(route["noDeniedReceiptOrEffect"], True)
                self.assertNotIn("separateNpmReceiptSha256", route)
                self.assertTrue(set(range(833, 839)).isdisjoint(probe for probe, _ in pairs))
                self.assertEqual(route["acknowledgement"], "gtk-launch-exit-zero")
                bound = receipt(route["canonicalClosureSha256"])
                for source in ("open_uri.rs", "open_uri_launcher.rs"):
                    self.assertIn("crates/relai-mcp/src/installed_action_protocol/" + source, bound["inputsSha256"])
            self.assertEqual(entry["stage"], 2)
            observed = receipt(entry["receiptSha256"])
            self.assertEqual(observed["linkedVerificationSha256"], pins["linkedVerification"])
            self.assertEqual(observed["jobUrl"], linked["jobUrl"])
            closure = receipt(observed["canonicalClosureSha256"])
            self.assertEqual(observed["implementationManifest"], "crates/relai-mcp/Cargo.toml")
            self.assertEqual(observed["implementationManifestSha256"],
                             closure["inputsSha256"][observed["implementationManifest"]])
            self.assertNotEqual(observed["sameAppOwnerWithheld"].get("workUnchanged"), 22)
            binding = entry["binding"]
            if binding in fresh_owners:
                selected, owner, withheld, expected_body = fresh_owners[binding]
                bridge, adapter, implementation, bridge_bytes = selected
                self.assertIn(f"crates/relai-mcp/src/{implementation}.rs", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithDirectExports"], [bridge])
                self.assertEqual(observed["selectedAdapter"], adapter)
                self.assertEqual(observed["selectedBridgeSha256"], module.sha256(bridge_bytes).hexdigest())
                self.assertEqual(npm["selectedBridgeSha256"][bridge], observed["selectedBridgeSha256"])
                self.assertEqual(observed["sameAppOwnerWithheld"], {owner: withheld})
                for key, value in expected_body.items():
                    self.assertEqual(observed[key], value)
                for negative in (withheld, observed.get("unauthenticatedDenied"), observed.get("wrongWorkDenied")):
                    self.assertNotIn(negative, {probe for probe, _ in pairs})
            if binding == "relai_computer:status":
                self.assertEqual(observed["selectedBridgeSha256"], module.sha256(new_computer[3]).hexdigest())
            if binding in work_owners:
                owner, role, unauthenticated, withheld = work_owners[binding]
                self.assertIn(f"crates/relai-mcp/src/work_{role.lower()}.rs", closure["inputsSha256"])
                self.assertEqual(observed["unauthenticatedDenied"], unauthenticated)
                self.assertEqual(observed["sameAppOwnerWithheld"], {owner: withheld, "unchanged": True})
                self.assertEqual(observed["retiredFiles"], [f"src/tools/legacyWork{role}.js"])
                self.assertEqual(observed["selectedAdapter"], f"src/mcp/installedWork{role}Ownership.js")
                self.assertEqual(observed["selectedAdapterSha256"], {
                    "Begin": "9ed59e49dd3f8a5c2ff3574a3b2d623c61ef65e8d0f702f5ca085cc30a7c2c9b",
                    "Finish": "345780165cecf24330e084c90fb9b5a9c5d7bcf1e0e99010c8ad4c46cedfdb1d",
                }[role])
                if owner == "workBegin":
                    self.assertEqual(observed["projectlessProbe"], 440)
                    self.assertEqual(observed["initialPlanRevision"], 1)
                    self.assertIs(observed["verifiedAuthoritySeal"], True)
                elif owner == "workFinish":
                    self.assertEqual([observed["projectlessIssuer"], observed["ordinaryClosureProbe"],
                                      observed["loopIssuer"], observed["iterationOnlyProbe"]], [350, 351, 352, 353])
                else:
                    self.assertEqual([observed["loopIssuer"], observed["closeProbe"],
                                      observed["terminalDuplicateProbe"]], [352, 354, 355])
                    self.assertIs(observed["summaryPreserved"], True)
            if binding in selected_owners:
                owner, implementation = selected_owners[binding]
                self.assertIn(f"crates/relai-mcp/src/{implementation}.rs", closure["inputsSha256"])
                first = expected[binding][1][0]
                self.assertEqual(observed["unauthenticatedDenied"], first + 8)
                self.assertEqual(observed["sameAppOwnerWithheld"][owner], first + 9)
                role = owner[0].upper() + owner[1:]
                if owner.startswith(("goal", "work", "process")):
                    process = owner.startswith("process")
                    location = "bridge" if process else "tools"
                    self.assertEqual(observed["retiredFiles"], [f"src/{location}/legacy{role}.js"])
                    field = "selectedOwnerDeclaration" if process else "selectedAdapter"
                    self.assertEqual(observed[field], f"src/mcp/installed{role}Ownership.js")
                    self.assertRegex(observed[field + "Sha256"], module.SHA)
                else:
                    if owner.startswith("inspect") or owner == "semanticSearch":
                        label = "Semantic" if owner == "semanticSearch" else role.removeprefix("Inspect")
                        bridge = "src/repository/intelligence/public" + label + ".js"
                        self.assertEqual(observed["workStatusProbe"], first + 1)
                        self.assertEqual(observed["originalResultProbe"], first + 2)
                    else:
                        bridge = {"draftPr": "src/repo/publicDraftPr.js",
                                  "browserStatus": "src/browser/statusOwner.js",
                                  "computerStatus": "src/computer/statusOwner.js"}[owner]
                    self.assertEqual(observed["replacedWithDirectExports"], [bridge])
                    self.assertRegex(observed["selectedBridgeSha256"], module.SHA)
                    if owner in ("inspectDefinition", "inspectImplementation"):
                        role = "InspectHover"
                    self.assertEqual(observed["selectedAdapter"], f"src/mcp/installed{role}.js")
                    if owner in ("inspectImpact", "inspectRelated", "inspectTrace", "inspectArchitecture",
                                 "inspectAudit", "semanticSearch"):
                        exported = "runSemanticSearch" if owner == "semanticSearch" else owner
                        if owner == "semanticSearch":
                            self.assertEqual(observed["retiredFiles"], ["src/repository/intelligence/fusion.js"])
                        raw = f"export {{ {exported} }} from '../../mcp/installed{role}.js';\n".encode("ascii")
                        self.assertEqual(observed["selectedBridgeSha256"], module.sha256(raw).hexdigest())
            if binding == "relai_process:read":
                self.assertEqual(observed["managedProcess"], {"start": 73, "stopAndReap": 360})
                self.assertEqual(observed["confirmedWriteProbe"], 232)
            if binding == "relai_work:goal_status":
                self.assertEqual(observed["stoppedGoalIssuers"],
                                 {"projectlessGoal": [112, 240], "configuredLoop": [114, 241]})
            if binding == "relai_inspect:references":
                self.assertEqual([observed["providerProbe"], observed["providerStatusProbe"],
                                  observed["providerResultProbe"]], [274, 275, 276])
            if entry["binding"] == "relai_validate:http":
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/http_probe.rs", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithImportFreeTripwires"], ["src/bridge/legacyHttpHealth.js"])
                self.assertEqual(observed["selectedBridge"], "src/bridge/httpProbe.js")
                self.assertEqual(observed["selectedAdapter"], "src/mcp/installedHttpProbe.js")
                self.assertEqual([observed["workspaceProbe"], observed["taskProbe"],
                                  observed["unchangedWorkProbe"]], [150, 151, 152])
                self.assertEqual(observed["unauthenticatedDenied"], 158)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"http": 159, "workBefore": 17, "workUnchanged": 140})
            if entry["binding"] == "relai_changes:tidy_plan":
                self.assertIn("crates/relai-mcp/src/live_read/checkpoint/tidy.rs", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithImportFreeTripwires"], ["src/bridge/legacyTidyPlan.js"])
                self.assertEqual(observed["selectedOwnerDeclaration"], "src/mcp/installedReplayOwnership.js")
                self.assertEqual([observed["explicitEmptyProbe"], observed["implicitOwnedProbe"],
                                  observed["setupEditProbe"]], [160, 161, 162])
                self.assertEqual(observed["ttlSeconds"], 900)
                self.assertEqual(observed["unauthenticatedDenied"], 168)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"implicitTidyPlan": 169, "unchangedShelfAndJournal": True,
                                  "workBefore": 17, "workUnchanged": 140})
            if binding == "relai_changes:tidy_run":
                for source in ("tidy/apply.rs", "tidy/apply/held.rs"):
                    self.assertIn(f"crates/relai-mcp/src/live_read/checkpoint/{source}", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithImportFreeTripwires"], ["src/bridge/legacyTidyRun.js"])
                self.assertEqual(observed["selectedOwnerDeclaration"], "src/mcp/installedReplayOwnership.js")
                self.assertEqual([observed["explicitEmptyProbe"], observed["implicitOwnedProbe"]], [470, 471])
                self.assertEqual(observed["planProbes"], [160, 161])
                self.assertEqual(observed["setupEditProbe"], 162)
                self.assertIs(observed["oneShot"], True)
                self.assertIs(observed["ambientPreserved"], True)
                self.assertEqual(observed["unauthenticatedDenied"], 478)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"implicitTidyRun": 479, "unchangedTargetPlanJournal": True})
            if binding == "relai_process:start":
                self.assertIn("crates/relai-mcp/src/process_list/start.rs", closure["inputsSha256"])
                self.assertEqual(observed["retiredFiles"], ["src/bridge/legacyProcessStart.js"])
                self.assertEqual(observed["selectedOwnerDeclaration"], "src/mcp/installedProcessStartOwnership.js")
                self.assertEqual(observed["selectedOwnerDeclarationSha256"],
                                 "b8e56ed556deec7eb25dc48da8bec3a64232370a2494461d955cf2128e298e24")
                self.assertEqual([observed["workScopedStartProbe"], observed["liveReadProbe"]], [73, 74])
                self.assertEqual(observed["unauthenticatedDenied"], 498)
                self.assertEqual(observed["sameAppOwnerWithheld"], {"processStart": 499, "unchangedGuests": True})
            if binding == "relai_compose:default":
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/compose.rs", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithDirectExports"], ["src/tools/composition.js"])
                self.assertEqual(observed["selectedAdapter"], "src/mcp/installedCompose.js")
                raw = b"export { composeTools } from '../mcp/installedCompose.js';\n"
                self.assertEqual(observed["selectedBridgeSha256"], module.sha256(raw).hexdigest())
                self.assertEqual([observed["nestedReadProbe"], observed["nestedTextSearchProbe"]], [14, 52])
                self.assertEqual(observed["distinctOwnersPerProbe"], 2)
                self.assertEqual(observed["sameAppOwnerWithheld"], {"compose": 19, "noCallsOrOutputs": True})
            if binding == "relai_publish:commit":
                self.assertIn("crates/relai-mcp/src/live_read/checkpoint/commit.rs", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithDirectExports"], ["src/repo/publicCommit.js"])
                self.assertEqual(observed["selectedAdapter"], "src/mcp/installedCommit.js")
                raw = b"export { commit } from '../mcp/installedCommit.js';\n"
                self.assertEqual(observed["selectedBridgeSha256"], module.sha256(raw).hexdigest())
                self.assertEqual([observed["explicitDryRunProbe"], observed["inferredCommitProbe"]], [480, 481])
                self.assertIs(observed["indexReconciled"], True)
                self.assertIs(observed["unrelatedIndexPreserved"], True)
                self.assertEqual(observed["unauthenticatedDenied"], 488)
                self.assertEqual(observed["sameAppOwnerWithheld"], {"commit": 489, "unchangedHeadIndexAndFixture": True})
            if binding == "relai_changes:restore":
                self.assertIn("crates/relai-mcp/src/live_read/checkpoint/restore.rs", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithDirectExports"], ["src/bridge/restore.js"])
                self.assertEqual(observed["selectedAdapter"], "src/mcp/installedRestore.js")
                raw = b"export { relaiRestorePaths } from '../mcp/installedRestore.js';\n"
                self.assertEqual(observed["selectedBridgeSha256"], module.sha256(raw).hexdigest())
                self.assertEqual([observed["explicitLiteralProbe"], observed["inferredWorkProbe"]], [460, 461])
                self.assertIs(observed["indexNotHead"], True)
                self.assertIs(observed["ambientPreserved"], True)
                self.assertEqual(observed["unauthenticatedDenied"], 468)
                self.assertEqual(observed["sameAppOwnerWithheld"], {"restore": 469, "unchangedTargetAndIndex": True})
            if entry["binding"] == "relai_inspect:diagnostics":
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/inspect_readiness.rs",
                              closure["inputsSha256"])
                self.assertEqual(observed["replacedWithDirectExports"],
                                 ["src/repository/intelligence/publicReadiness.js"])
                self.assertEqual(observed["selectedBridgeSha256"],
                                 "35fa4d2ff11c547c110a37f736a603640549cf498f22166ae541c04af42edc42")
                self.assertEqual(observed["selectedAdapter"], "src/mcp/installedInspectReadiness.js")
                self.assertEqual([observed["taskProbe"], observed["workStatusProbe"],
                                  observed["originalResultProbe"]], [180, 181, 182])
                self.assertIs(observed["diagnosticsExecuted"], False)
                self.assertEqual(observed["orderedReadiness"], ["make:Doctor", "make:lint"])
                self.assertEqual(observed["unauthenticatedDenied"], 188)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"inspectDiagnostics": 189, "restoredInspect": 180,
                                  "workBefore": 17, "workUnchanged": 140})
            if entry["binding"] == "relai_work:plan":
                self.assertIn("crates/relai-mcp/src/work_plan.rs", closure["inputsSha256"])
                self.assertEqual(observed["retiredFiles"], ["src/tools/legacyWorkPlan.js"])
                self.assertEqual(observed["selectedAdapter"], "src/mcp/installedWorkPlanOwnership.js")
                self.assertEqual(observed["selectedAdapterSha256"],
                                 "cad9ce785fbb0d050dc26dcb1c301633f33722815863c8e511348b3b5dab8bef")
                self.assertEqual([observed["replacementProbe"], observed["unchangedRetryProbe"]], [170, 171])
                self.assertEqual(observed["observedPlanRevision"], 2)
                self.assertEqual(observed["unauthenticatedDenied"], 178)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"workPlan": 179, "workBefore": 17, "workUnchanged": 140})
            if entry["binding"] == "relai_work:status":
                self.assertIn("crates/relai-mcp/src/work_result/status.rs", closure["inputsSha256"])
                self.assertEqual(observed["retiredFiles"], ["src/tools/legacyWorkStatus.js"])
                self.assertEqual(observed["selectedAdapter"], "src/mcp/installedWorkStatusOwnership.js")
                self.assertEqual([observed["producerProbe"], observed["bodylessPageProbe"],
                                  observed["cursorDetailProbe"]], [26, 141, 142])
                self.assertEqual(observed["unauthenticatedDenied"], 148)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"workStatus": 22, "workBefore": 17, "restoredStatus": 140})
            if entry["binding"] == "relai_changes:diff":
                self.assertIn("crates/relai-mcp/src/live_read/diff.rs", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithImportFreeTripwires"], ["src/bridge/legacyPublicDiff.js"])
                self.assertEqual(observed["selectedOwnerDeclaration"], "src/mcp/installedReplayOwnership.js")
                self.assertEqual([observed["workspaceProbe"], observed["taskProbe"],
                                  observed["stagedProbe"], observed["keyOnlyProbe"]], [130, 131, 132, 133])
                self.assertEqual(observed["unauthenticatedDenied"], 138)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"implicitDiff": 139, "workUnchanged": 140, "shelfUnchanged": True})
            if entry["binding"] == "relai_validate:checks":
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/checks.rs", closure["inputsSha256"])
                self.assertIn("crates/relai-mcp/src/installed_action_protocol/exec.rs", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithDirectExports"], ["src/bridge/validation.js"])
                self.assertEqual(observed["selectedAdapter"], "src/mcp/installedChecks.js")
                self.assertEqual([observed["workspaceProbe"], observed["workProbe"]], [120, 121])
                self.assertEqual(observed["workUnchangedAfterChecks"], 122)
                self.assertEqual(observed["unauthenticatedDenied"], 128)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"checks": 129, "workUnchanged": 140, "restoredChecks": 120})
            if entry["binding"] == "relai_changes:checkpoint":
                self.assertIn("crates/relai-mcp/src/live_read/checkpoint.rs", closure["inputsSha256"])
                self.assertIn("crates/relai-mcp/src/live_read/checkpoint/store.rs", closure["inputsSha256"])
                self.assertEqual(observed["replacedWithImportFreeTripwires"], ["src/reviewCheckpointIssuer.js"])
                self.assertEqual(observed["selectedOwnerDeclaration"], "src/mcp/installedReplayOwnership.js")
                self.assertEqual([observed["workspaceProbe"], observed["taskProbe"]], [64, 66])
                self.assertEqual(observed["subsequentReplayProbes"], [60, 61])
                self.assertEqual(observed["unauthenticatedDenied"], 68)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"checkpoint": 67, "workUnchanged": 140, "shelfUnchanged": True})
            if entry["binding"] == "relai_work:result":
                self.assertIn("crates/relai-mcp/src/work_result.rs", closure["inputsSha256"])
                self.assertEqual(observed["retiredFiles"], ["src/tools/legacyOperationResult.js"])
                self.assertEqual(observed["selectedAdapter"], "src/mcp/installedWorkResultOwnership.js")
                self.assertEqual(observed["originalExecProbe"], 26)
                self.assertEqual(observed["compactStatusBeforeAndAfter"], [100, 103])
                self.assertEqual(observed["unauthenticatedDenied"], 108)
                self.assertEqual(observed["sameAppOwnerWithheld"],
                                 {"workResult": 109, "workUnchanged": 140, "restoredResult": 102})
                self.assertEqual(observed["scopedResultProbe"], 101)
                self.assertIs(observed["scopedResultMayPrecedeCursor"], True)
            dispatch = observed["productionDispatch"]
            self.assertEqual(dispatch["routedBinding"], entry["binding"])
            self.assertEqual(dispatch["serviceSha256"], linked["linuxServiceSha256"])
            self.assertEqual(dispatch["releaseArtifactSha256"], linked["releaseArtifactSha256"])
            self.assertEqual(dispatch["implementationCrate"], "crates/relai-mcp")
            marker, probes = expected[entry["binding"]]
            prefix = f"RELAI_INSTALLED_DEB_{marker}_DISPATCH="
            calls = [json.loads(line.removeprefix(prefix), object_pairs_hook=module.unique)
                     for line in lines if line.startswith(prefix)]
            self.assertEqual([call["lifecycle"] for call in calls], ["upgrade", "fresh"])
            for call in calls:
                section = installs[call["lifecycle"]]
                self.assertEqual(sum(line.startswith(prefix) for line in section), 1)
                self.assertEqual(call["verifiedProbes"], probes)
                self.assertEqual(observed["lifecycleProbes"][call["lifecycle"]], probes)
                self.assertEqual(call["productionDispatch"], {**dispatch, "implementationCrate": "relai-mcp"})
        self.assertIn(f"SHA256 {linked['linuxServiceSha256']}  ./usr/libexec/rel-ai-mcp-launcher/relai-mcp", lines)
        self.assertIn(f"SHA256 {linked['releaseArtifactSha256']}  relai-native-release-input.deb", lines)
        self.assertIn("RELAI_LINUX_DEB_NATIVE_ARCHIVE=package=rel-ai-mcp-launcher version=1.3.0 "
                      f"sha256={linked['releaseArtifactSha256']}", lines)
        self.assertEqual(sum(line.startswith("RELAI_INSTALLED_DEB_OWNER_LOSS=") for line in lines), 2)
        self.assertEqual(lines.count("RELAI_INSTALLED_DEB_SEARCH_OWNER_LOSS=same-app authenticated denied restored"), 2)
        self.assertIn("RELAI_NATIVE_DEB_SEARCH_PAYLOAD=rust-text no-node-text-effect semantic-preserved "
                      f"artifact_sha256={linked['releaseArtifactSha256']}", lines)
        self.assertEqual(lines.count("RELAI_INSTALLED_DEB_EXEC_OWNER_LOSS=same-app authenticated exec-denied non-retryable"), 2)
        self.assertEqual(lines.count("RELAI_INSTALLED_DEB_RETAINED_READ=work-scoped installed-exec exact-byte-cursor canonical-child"), 2)
        self.assertEqual(lines.count("RELAI_INSTALLED_DEB_PROCESS_LIST_OWNER_LOSS=same-app authenticated denied restored"), 2)
        self.assertEqual(lines.count("RELAI_INSTALLED_DEB_REPLAY_OWNER_LOSS=same-app authenticated denied restored"), 2)
        self.assertIn("RELAI_NATIVE_DEB_CHECKPOINT_PAYLOAD=rust-default no-legacy-issuer "
                      f"artifact_sha256={linked['releaseArtifactSha256']}", lines)
        self.assertIn("RELAI_NATIVE_DEB_REPLAY_PAYLOAD=rust-default no-legacy-verifier no-review-replay-wasm "
                      f"artifact_sha256={linked['releaseArtifactSha256']}", lines)
        self.assertEqual(lines.count("RELAI_INSTALLED_DEB_HISTORY_OWNER_LOSS=same-app authenticated denied restored"), 2)
        self.assertIn("RELAI_NATIVE_DEB_READ_PAYLOAD=rust-default no-node-read-effects no-read-selection "
                      f"artifact_sha256={linked['releaseArtifactSha256']}", lines)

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
            self.assertEqual(result["unverifiedStageBindings"], 16)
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
            self.assertEqual([result["cumulativeConfirmedAtLeast"][i] for i in range(1, 6)], [84, 1, 1, 1, 1])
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
