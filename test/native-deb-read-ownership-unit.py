#!/usr/bin/env python3
"""No build/install/service: explicit DEB declaration and staged receipt tests."""
import ast
import base64
import copy
import errno
import hashlib
import io
import inspect
import json
import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import runpy
import select
import signal
import socket
import subprocess
import sys
import tempfile
import textwrap
import unittest
import uuid
import zlib
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
PACKAGER = ROOT / "scripts/package-native-desktop-linux.py"
PACKAGE = runpy.run_path(str(PACKAGER))
DECLARE = PACKAGE["declare_installed_read_owner"]
STAGE = PACKAGE["stage_service_resources"]
SMOKE = runpy.run_path(str(ROOT / "scripts/smoke-installed-native-desktop-linux.py"))
UPGRADE = runpy.run_path(str(ROOT / "scripts/verify-linux-native-deb-upgrade.py"))
DECLARED = SMOKE["declared_deb_read_owner"]
SELECTION = SMOKE["require_deb_read_selection"]
MODULE = "src/mcp/installedReadOwnership.js"
UNSELECTED = b"export const INSTALLED_READ_OWNER = 'unselected';\n"
SELECTED = b"export const INSTALLED_READ_OWNER = 'linux-x64-deb-rust';\n"
EFFECT_PATHS = ("src/bridge/legacyRead.ts", "src/artifactResources.js")
PROJECTION = "bin/relai-native/read-selection/project.wasm"
REMOVED = ("src/bridge/readCursor.js", "src/bridge/readSelection.js", "src/budgetResolver.ts", PROJECTION)
EXEC_PATHS = ("src/bridge/execOwner.js", "src/isolatedExecution.js", "src/tools/workHistoryProjection.js")


@unittest.skipUnless(sys.platform == "linux", "Linux DEB executable permissions")
class DebExtensionUnpacker(unittest.TestCase):
    def test_unprivileged_execute_mode_and_exact_receipt(self):
        verify = UPGRADE["verify_extension_unpacker"]
        with tempfile.TemporaryDirectory() as tmp:
            resources = Path(tmp)
            helper = resources / UPGRADE["SEVEN_ZIP"]
            helper.parent.mkdir(parents=True)
            helper.write_bytes(b"fixture")
            receipt = resources / "relai-service-runtime.json"
            row = {"path": UPGRADE["SEVEN_ZIP"], "bytes": 7,
                   "sha256": hashlib.sha256(b"fixture").hexdigest(), "executable": True}
            receipt.write_text(json.dumps({"files": [row]}))
            # Even an executable owner's private copy is unusable after a root install.
            for mode in (0o644, 0o744, 0o750, 0o775, 0o4755):
                helper.chmod(mode)
                with self.subTest(mode=oct(mode)), self.assertRaises(UPGRADE["UpgradeFailure"]):
                    verify(resources)
            helper.chmod(0o755)
            verify(resources)
            for rows in ([], [row, row], [dict(row, executable=False)], [dict(row, bytes=8)],
                         [dict(row, sha256="0" * 64)]):
                receipt.write_text(json.dumps({"files": rows}))
                with self.subTest(rows=rows), self.assertRaises(UPGRADE["UpgradeFailure"]):
                    verify(resources)


class ArtifactLeaseWitness(unittest.TestCase):
    @unittest.skipUnless(sys.platform == "linux", "Linux file lease fixture")
    def test_fixture_reopen_waits_for_the_exact_live_executable_witness(self):
        payload = b"only the synthetic fixture bytes"
        probe = """
import os, sys
fd = os.open(sys.argv[1], os.O_PATH | os.O_NOFOLLOW | os.O_CLOEXEC)
try:
    with open(f"/proc/self/fd/{fd}", "rb") as source:
        sys.stdout.buffer.write(source.read())
finally:
    os.close(fd)
"""
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch) / "read-proof.bin"
            path.write_bytes(payload)
            expected = Path(sys.executable).resolve(strict=True)
            pin = expected.stat()
            expected_hash = hashlib.sha256(expected.read_bytes()).hexdigest()
            old_mask = signal.pthread_sigmask(signal.SIG_BLOCK, set())
            child = None
            observed = {}

            def send():
                nonlocal child
                with subprocess.Popen([str(expected), "-I", "-c", probe, str(path)],
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
                    output, error = child.communicate(timeout=4)
                    self.assertEqual((child.returncode, output, error), (0, payload, b""))
                    return 200, b"{}"

            def observe():
                # This single child has already been measured while blocked by the lease.
                # A second open after release races its normal exit, as in the #26 fixture below.
                if child is None or child.pid in observed or child.poll() is not None:
                    return
                with Path(f"/proc/{child.pid}/exe").open("rb") as executable:
                    actual = os.fstat(executable.fileno())
                    self.assertEqual((actual.st_dev, actual.st_ino), (pin.st_dev, pin.st_ino))
                    self.assertEqual(hashlib.file_digest(executable, "sha256").hexdigest(), expected_hash)
                observed[child.pid] = True

            result = SMOKE["request_with_action_observation"](send, observe, observed,
                expected_owners=1, fixture_lease=(16, path, payload))
            self.assertEqual(result, (200, b"{}"))
            self.assertEqual(observed, {child.pid: True})
            self.assertEqual(signal.pthread_sigmask(signal.SIG_BLOCK, set()), old_mask)
            self.assertNotIn(signal.SIGIO, signal.sigpending())
            self.assertEqual(path.read_bytes(), payload)

            # A substituted inode (hardlink), malformed bytes, or missing
            # witness must fail, never silently degrade to a timing sample.
            alias = path.with_name("alias")
            alias.hardlink_to(path)
            with self.assertRaisesRegex(RuntimeError, "exact owned fixture file"):
                SMOKE["request_with_action_observation"](send, observe, {},
                    expected_owners=1, fixture_lease=(16, path, payload))
            alias.unlink()
            with self.assertRaisesRegex(RuntimeError, "exact owned fixture file"):
                SMOKE["request_with_action_observation"](send, observe, {},
                    expected_owners=1, fixture_lease=(16, path, b"wrong bytes"))
            with self.assertRaisesRegex(RuntimeError, "blocked pinned child"):
                SMOKE["request_with_action_observation"](lambda: (200, b"{}"), lambda: None, {},
                    expected_owners=1, fixture_lease=(16, path, payload))
            self.assertEqual(signal.pthread_sigmask(signal.SIG_BLOCK, set()), old_mask)
            self.assertEqual(path.read_bytes(), payload)

    @unittest.skipUnless(sys.platform == "linux", "Linux file lease fixture")
    def test_retained_exec_lease_pins_live_controller_after_early_running_reply(self):
        payload = b"inert retained stdout"
        controller_code = (
            "import subprocess, sys\n"
            "assert sys.stdin.buffer.read(1) == b'G'\n"
            "subprocess.run(['/usr/bin/cat', sys.argv[1]], check=True)\n"
        )
        running = (200, b'{"id":26,"result":{"isError":false,"structuredContent":{"ok":true,"status":"running"}}}')
        request = SMOKE["request_with_action_observation"]
        expected = Path(sys.executable).resolve(strict=True)
        pin = expected.stat()
        expected_hash = hashlib.sha256(expected.read_bytes()).hexdigest()
        initial_mask = signal.pthread_sigmask(signal.SIG_BLOCK, set())
        real_wait = signal.sigtimedwait
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch) / "read-proof.bin"
            path.write_bytes(payload)
            for early in (False, True):
                with self.subTest(early=early):
                    controller = None
                    admitted = []
                    futures = []
                    observed = {}
                    argv = [str(expected), "-I", "-c", controller_code, str(path)]

                    class RecordedExecutor(ThreadPoolExecutor):
                        def submit(self, *args, **kwargs):
                            future = super().submit(*args, **kwargs)
                            futures.append(future)
                            return future

                    def admit_cat():
                        controller.stdin.write(b"G")
                        controller.stdin.flush()
                        admitted.append(True)

                    def send():
                        nonlocal controller
                        controller = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
                        if early:
                            return running
                        admit_cat()
                        output, _ = controller.communicate(timeout=4)
                        self.assertEqual((output, controller.returncode), (payload, 0))
                        return 200, b"{}"

                    def wait(mask, timeout):
                        if early and timeout > 0 and not admitted:
                            # Cat cannot enter the kernel until the public
                            # running Future is already complete. No sleep.
                            self.assertEqual(futures[0].result(timeout=1), running)
                            admit_cat()
                        return real_wait(mask, timeout)

                    def observe():
                        if observed:
                            return
                        key = SMOKE["process_identity"](controller.pid)
                        self.assertEqual(key[0], os.getpid())
                        proc = Path("/proc") / str(controller.pid)
                        self.assertEqual((proc / "cmdline").read_bytes().rstrip(b"\0").split(b"\0"),
                                         [os.fsencode(arg) for arg in argv])
                        with (proc / "exe").open("rb") as executable:
                            current = os.fstat(executable.fileno())
                            self.assertEqual((current.st_dev, current.st_ino), (pin.st_dev, pin.st_ino))
                            self.assertEqual(hashlib.file_digest(executable, "sha256").hexdigest(), expected_hash)
                        self.assertEqual(SMOKE["process_identity"](controller.pid), key)
                        observed[(controller.pid, key[1])] = True

                    try:
                        with mock.patch.dict(request.__globals__, ThreadPoolExecutor=RecordedExecutor), \
                             mock.patch.object(signal, "sigtimedwait", side_effect=wait):
                            reply = request(send, observe, observed, expected_owners=1,
                                            fixture_lease=(26, path, payload))
                        self.assertEqual(reply, running if early else (200, b"{}"))
                        self.assertEqual(list(observed.values()), [True])
                        if early:
                            output, _ = controller.communicate(timeout=4)
                            self.assertEqual((output, controller.returncode), (payload, 0))
                    finally:
                        if controller is not None and controller.poll() is None:
                            controller.kill()
                            controller.communicate(timeout=4)
            other = path.with_name("other.bin")
            other.write_bytes(payload)

            def wrong_target():
                self.assertEqual(other.read_bytes(), payload)
                return running

            with self.assertRaisesRegex(RuntimeError, r"Fixture #26 could not confirm its blocked pinned child"):
                request(wrong_target, lambda: self.fail("Wrong file broke the fixture lease"), {},
                        expected_owners=1, fixture_lease=(26, path, payload))
            self.assertEqual(path.read_bytes(), payload)
            self.assertEqual(signal.pthread_sigmask(signal.SIG_BLOCK, set()), initial_mask)
            self.assertNotIn(signal.SIGIO, signal.sigpending())

    def test_resource_diagnostic_is_distinct_from_tools_and_json_rpc_errors(self):
        shape = SMOKE["action_child_reply_shape"]
        body = {"jsonrpc": "2.0", "id": 16, "result": {"contents": [
            {"uri": "relai://artifact/inert", "mimeType": "application/octet-stream", "blob": "WA=="}]}}
        encoded = json.dumps(body).encode()
        self.assertEqual(shape(200, encoded, 16), "resource-success")
        self.assertEqual(shape(200, b"data: " + encoded + b"\n\n", 16), "resource-success")
        self.assertEqual(shape(200, encoded, 15), "unclassified")
        self.assertEqual(shape(200, b'{"id":16,"error":{"code":-32603}}', 16), "rpc-error")
        self.assertEqual(shape(401, encoded, 16), "non-ok-http")


class BrowserTabsInstalledFixture(unittest.TestCase):
    def test_browser_stop_process_refusals_are_bounded_and_never_admit_a_title(self):
        observe = SMOKE["browser_stop_process_profile"]
        chrome = b"/opt/google/chrome/chrome"
        pipe = b"--remote-debugging-pipe"
        profile = b"--user-data-dir=/private-profile-sentinel"
        payload = b"\0".join((chrome, pipe, profile)) + b"\0"
        executable = Path(__file__)
        pin = executable.stat()
        self.assertEqual(observe(47, (47, 155), payload, executable, pin), Path("/private-profile-sentinel"))
        for parent, raw, expected, reason in (
            (49, payload, pin, "parent"),
            (47, chrome + b"\0" + profile, pin, "debug-pipe"),
            (47, payload + b"--headless\0", pin, "headless"),
            (47, payload + b"--headless=secret-sentinel\0", pin, "headless"),
            (47, chrome + b"\0" + pipe, pin, "profile-arity"),
            (47, payload + profile, pin, "profile-arity"),
            (47, payload, PACKAGER.stat(), "executable-inode"),
            (47, b" ".join((chrome, pipe, profile)) + b"\0", pin, "debug-pipe; argv=flattened-title"),
        ):
            with self.subTest(reason=reason), self.assertRaises(RuntimeError) as caught:
                observe(47, (parent, 155), raw, executable, expected)
            message = str(caught.exception)
            self.assertIn("check=" + reason, message)
            self.assertNotRegex(message, r"sentinel|/|155")
        with self.assertRaisesRegex(RuntimeError, "exceeded their bound"):
            observe(47, (47, 155), payload + b"x" * 16384, executable, pin)

    def test_xauthority_record_requires_only_the_intended_local_display(self):
        record = SMOKE["require_disposable_x11_record"]
        fields = (b"fixture-local", b"165", b"MIT-MAGIC-COOKIE-1", b"private-cookie!!")
        specimen = b"\x01\x00" + b"".join(len(value).to_bytes(2, "big") + value for value in fields)
        record(specimen, b"165")
        for candidate, display in (
            (specimen, b"166"), (specimen + specimen, b"165"),
            (specimen[:-1], b"165"), (b"\xff\xff" + specimen[2:], b"165"),
        ):
            with self.assertRaises(RuntimeError) as caught:
                record(candidate, display)
            self.assertNotIn("private-cookie", str(caught.exception))

    def test_start_denial_is_only_the_withheld_probe_and_never_publishes_launch_data(self):
        check = SMOKE["require_withheld_reply"]

        def reply(**extra):
            return {"result": {"isError": True, "structuredContent": {
                "ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", **extra}, "content": [{"type": "text"}]}}

        check(reply(), "browser-start", probe_id=709)
        for probe, body in ((700, reply()), (701, reply()), (644, reply()), (709, reply(errorCode="WRONG"))):
            with self.assertRaisesRegex(RuntimeError, "wrong owner"):
                check(body, "browser-start", probe_id=probe)
        for field in ("sessionId", "activeTabId", "tabId", "viewport", "url", "title", "tabs", "browserEngine",
                      "profile", "handoff", "browserProduct", "reused", "statusCode", "createdAt", "frames",
                      "ordinal", "scheme", "timeoutMs", "browserStartRequest"):
            with self.assertRaisesRegex(RuntimeError, "disclosed a prospective session"):
                check(reply(**{field: "private"}), "browser-start", probe_id=709)

    def test_open_tab_denials_require_the_exact_foreign_or_withheld_probe(self):
        check = SMOKE["require_withheld_reply"]
        for kind, probe, code in (("browser-open-tab", 667, "NATIVE_ACTION_UNAVAILABLE"),
                                   ("browser-open-tab-task", 666, "BROWSER_SESSION_TASK_MISMATCH")):
            def reply(**extra):
                return {"result": {"isError": True, "structuredContent": {
                    "ok": False, "errorCode": code, **extra}, "content": [{"type": "text"}]}}
            check(reply(), kind, probe_id=probe)
            for field in ("tabs", "tabId", "sessionId", "activeTabId", "statusCode", "title", "url",
                          "ordinal", "frames", "destination", "browserOpenTabRequest"):
                with self.assertRaisesRegex(RuntimeError, "disclosed page data"):
                    check(reply(**{field: "not-public"}), kind, probe_id=probe)
            for body, number in ((reply(errorCode="WRONG"), probe), (reply(), 645)):
                with self.assertRaisesRegex(RuntimeError, "wrong owner"):
                    check(body, kind, probe_id=number)

    def test_tabs_denials_are_scoped_and_do_not_admit_inventory(self):
        check = SMOKE["require_withheld_reply"]
        for kind, code in (("browser-tabs", "NATIVE_ACTION_UNAVAILABLE"),
                           ("browser-tabs-task", "BROWSER_SESSION_TASK_MISMATCH")):
            def reply(**extra):
                return {"result": {"isError": True, "structuredContent": {
                    "ok": False, "errorCode": code, **extra}, "content": [{"type": "text"}]}}
            check(reply(), kind)
            for field in ("tabs", "tabId", "sessionId", "activeTabId", "count", "title", "url"):
                with self.assertRaisesRegex(RuntimeError, "disclosed inventory"):
                    check(reply(**{field: "not-public"}), kind)
            with self.assertRaisesRegex(RuntimeError, "wrong owner"):
                check(reply(errorCode="WRONG"), kind)


    def test_download_denials_require_no_file_or_browser_metadata(self):
        check = SMOKE["require_withheld_reply"]
        for probe, kind, code in ((779, "browser-download", "NATIVE_ACTION_UNAVAILABLE"),
                                  (778, "browser-download-task", "BROWSER_SESSION_TASK_MISMATCH")):
            def reply(part="text", **extra):
                return {"result": {"isError": True, "structuredContent": {
                    "ok": False, "errorCode": code, **extra}, "content": [{"type": part}]}}
            check(reply(), kind, probe_id=probe)
            with self.assertRaisesRegex(RuntimeError, "wrong owner"):
                check(reply(), kind, probe_id=778 if probe == 779 else 779)
            for key in ("sha256", "bytes", "sessionId", "tabId", "activeTabId", "changed", "url", "path", "suggestedFilename"):
                with self.assertRaisesRegex(RuntimeError, "disclosed file data"):
                    check(reply(**{key: "not-public"}), kind, probe_id=probe)
            with self.assertRaisesRegex(RuntimeError, "wrong owner"):
                check(reply(errorCode="WRONG"), kind, probe_id=probe)
            with self.assertRaisesRegex(RuntimeError, "non-text-content"):
                check(reply(part="image"), kind, probe_id=probe)

    def test_screenshot_proof_requires_exact_viewport_and_document_pixels(self):
        require_png = SMOKE["require_browser_fixture_png"]

        def png(width, height):
            def chunk(kind, payload):
                return (len(payload).to_bytes(4, "big") + kind + payload
                        + zlib.crc32(kind + payload).to_bytes(4, "big"))
            return (b"\x89PNG\r\n\x1a\n"
                    + chunk(b"IHDR", width.to_bytes(4, "big") + height.to_bytes(4, "big") + b"\x08\x00\x00\x00\x00")
                    + chunk(b"IDAT", zlib.compress((b"\x00" * (width + 1)) * height))
                    + chunk(b"IEND", b""))

        def evidence(width, height):
            payload = png(width, height)
            return base64.b64encode(payload).decode("ascii"), {"width": width, "height": height, "bytes": len(payload)}

        viewport, document = (1440, 900), (1536, 1536)
        viewport_data = evidence(*viewport)
        doc_data, metadata = evidence(*document)
        require_png(*viewport_data, full_page=False, expected=viewport)
        require_png(doc_data, metadata, full_page=True, expected=document)

        for data, image, field in (
            (*evidence(1425, 1536), "geometry"),  # model a document narrowed by a headed scrollbar
            (*evidence(1536, 1500), "geometry"),
            (*viewport_data, "geometry"),
            (doc_data, {**metadata, "width": 1440}, "metadata"),
            (doc_data, {**metadata, "bytes": metadata["bytes"] - 1}, "bytes"),
            ("private-fixture-sentinel\n" + doc_data, metadata, "base64"),
            (base64.b64encode(b"x" + png(*document)[1:]).decode("ascii"), metadata, "header"),
        ):
            with self.subTest(field=field), self.assertRaisesRegex(RuntimeError, field + "=false") as caught:
                require_png(data, image, full_page=True, expected=document)
            self.assertRegex(str(caught.exception),
                             r"stage=full-page, bytes=(true|false), base64=(true|false), header=(true|false), "
                             r"metadata=(true|false), geometry=(true|false), "
                             r"actual=[0-9]+x[0-9]+, expected=1536x1536")
            self.assertNotIn(doc_data, str(caught.exception))
            self.assertNotIn("private-fixture-sentinel", str(caught.exception))

    def test_screenshot_denials_require_text_only_without_browser_pixels_or_metadata(self):
        check = SMOKE["require_withheld_reply"]
        for number, kind, code in ((696, "browser-wait-user", "BROWSER_USER_CONTROL_ACTIVE"),
                                   (697, "browser-screenshot-user", "BROWSER_USER_CONTROL_ACTIVE"),
                                   (698, "browser-screenshot-task", "BROWSER_SESSION_TASK_MISMATCH"),
                                   (699, "browser-screenshot", "NATIVE_ACTION_UNAVAILABLE")):
            def reply(part="text", **extra):
                return {"result": {"isError": True, "structuredContent": {
                    "ok": False, "errorCode": code, **extra}, "content": [{"type": part}]}}
            check(reply(), kind, probe_id=number)
            with self.assertRaisesRegex(RuntimeError, "wrong owner"):
                check(reply(), kind, probe_id=690)
            for key in ("image", "viewport", "sessionId", "tabId", "activeTabId", "title", "url", "frames"):
                with self.assertRaisesRegex(RuntimeError, "disclosed pixels"):
                    check(reply(**{key: "not-public"}), kind, probe_id=number)
            with self.assertRaisesRegex(RuntimeError, "wrong owner"):
                check(reply(errorCode="WRONG"), kind, probe_id=number)
            with self.assertRaisesRegex(RuntimeError, "non-text-content"):
                check(reply(part="image"), kind, probe_id=number)


class BrowserCloseTabInstalledFixture(unittest.TestCase):
    def test_close_tab_denials_reject_wrong_codes_and_private_inventory(self):
        check = SMOKE["require_browser_close_tab_denial"]
        for probe, code in ((669, "BROWSER_SESSION_TASK_MISMATCH"), (670, "NATIVE_ACTION_UNAVAILABLE")):
            def reply(**extra):
                return {"result": {"isError": True, "structuredContent": {
                    "ok": False, "errorCode": code, **extra}, "content": [{"type": "text"}]}}
            check(reply(), probe)
            for field in ("sessionId", "tabId", "activeTabId", "status", "tabs", "url", "count", "closeFailed", "ordinal"):
                with self.assertRaisesRegex(RuntimeError, "refusal was not exact"):
                    check(reply(**{field: "withheld-fixture-data"}), probe)
            for invalid, wrong_probe in ((reply(errorCode="WRONG"), probe), (reply(), 668)):
                with self.assertRaisesRegex(RuntimeError, "refusal was not exact"):
                    check(invalid, wrong_probe)

    def test_close_tab_schedules_only_one_success_for_same_denied_active_slot(self):
        from contextlib import nullcontext

        dispatch = SMOKE["prove_selected_deb_browser_close_tab"]
        seen, workspace = [], SMOKE["PROJECT_ALIAS"]
        session, active, survivor = "browser-private-fixture", "tab-private-right", "tab-private-left"

        def request(action, **args):
            return {"name": "relai_browser", "arguments": {
                "workspace": workspace, "work_id": "work-owner", "action": action, **args}}

        def call(probe, method, params, **kw):
            seen.append((probe, method, params, kw))
            if probe != 668:
                return {"structuredContent": {"ok": False, "errorCode": "inert negative"}}
            return {"structuredContent": {"ok": True, "workspace": workspace, "action": "close_tab",
                "status": "closed", "sessionId": session, "tabId": active, "activeTabId": survivor,
                "profile": "ephemeral"}}

        with mock.patch.dict(dispatch.__globals__, WITHHELD_OBSERVER_ORIGIN=object(),
                             withheld_deb_owner=lambda *_: nullcontext()), mock.patch("builtins.print"):
            dispatch(call, request, 10, object(), "work-other", session, active, survivor)
        self.assertEqual(seen, [
            (669, "tools/call", request("close_tab", sessionId=session, tabId=active, work_id="work-other"),
             {"refusal": "browser-close-tab"}),
            (670, "tools/call", request("close_tab", sessionId=session, tabId=active),
             {"refusal": "browser-close-tab"}),
            (668, "tools/call", request("close_tab", sessionId=session, tabId=active), {"canonical": True}),
        ])
class BrowserHandoffInstalledFixture(unittest.TestCase):
    def test_exact_denials_require_closed_probe_and_do_not_disclose_control_state(self):
        check = SMOKE["require_withheld_reply"]
        expected = {
            721: ("browser-handoff-task", "BROWSER_SESSION_TASK_MISMATCH", "handoff"),
            722: ("browser-handoff", "NATIVE_ACTION_UNAVAILABLE", "handoff"),
            724: ("browser-handoff-user", "BROWSER_USER_CONTROL_ACTIVE", "snapshot"),
        }
        self.assertEqual(SMOKE["BROWSER_HANDOFF_DENIALS"], expected)
        for probe, (kind, code, _) in expected.items():
            def reply(**extra):
                return {"result": {"isError": True, "structuredContent": {
                    "ok": False, "errorCode": code, **extra}, "content": [{"type": "text"}]}}
            check(reply(), kind, probe_id=probe)
            for field in ("sessionId", "tabId", "activeTabId", "handoff", "reason", "profile",
                          "status", "url", "title", "snapshot", "frames", "ordinal"):
                with self.assertRaisesRegex(RuntimeError, "leaked control data"):
                    check(reply(**{field: "private-tab-state"}), kind, probe_id=probe)
            with self.assertRaisesRegex(RuntimeError, "wrong owner"):
                check(reply(errorCode="WRONG"), kind, probe_id=probe)
            with self.assertRaisesRegex(RuntimeError, "kind=" + kind):
                check(reply(), kind, probe_id=640)


class BrowserSnapshotInstalledFixture(unittest.TestCase):
    def test_exact_denials_bind_probe_and_refuse_page_content(self):
        check = SMOKE["require_withheld_reply"]
        expected = {718: ("browser-snapshot-task", "BROWSER_SESSION_TASK_MISMATCH"),
                    719: ("browser-snapshot", "NATIVE_ACTION_UNAVAILABLE")}
        self.assertEqual(SMOKE["BROWSER_SNAPSHOT_DENIALS"], expected)
        for probe, (kind, code) in expected.items():
            def reply(text="", **extra):
                return {"result": {"isError": True, "structuredContent": {
                    "ok": False, "errorCode": code, **extra}, "content": [{"type": "text", "text": text}]}}
            check(reply(), kind, probe_id=probe)
            for field in ("snapshot", "snapshotPrefix", "sessionId", "tabId", "activeTabId", "title", "url",
                          "frames", "units", "suffix", "ordinal", "maxUnits"):
                with self.assertRaisesRegex(RuntimeError, "attributed page"):
                    check(reply(**{field: "private"}), kind, probe_id=probe)
            for bad in (reply(errorCode="WRONG"), reply("Browser semantic fixture"), reply("button#layout-row-0-")):
                with self.assertRaisesRegex(RuntimeError, "attributed page"):
                    check(bad, kind, probe_id=probe)
            with self.assertRaisesRegex(RuntimeError, "attributed page"):
                check(reply(), kind, probe_id=640)


class BrowserResumeInstalledFixture(unittest.TestCase):
    def test_resume_denials_keep_live_user_control_and_original_scope(self):
        check = SMOKE["require_withheld_reply"]
        for probe, (kind, code, _) in SMOKE["BROWSER_RESUME_DENIALS"].items():
            def reply(**extra):
                return {"result": {"isError": True, "structuredContent": {
                    "ok": False, "errorCode": code, **extra}, "content": [{"type": "text"}]}}
            check(reply(), kind, probe_id=probe)
            for key in ("sessionId", "activeTabId", "tabId", "status", "snapshot", "profile",
                        "handoff", "url", "title", "control", "turn", "ordinal"):
                with self.assertRaisesRegex(RuntimeError, "disclosed browser state"):
                    check(reply(**{key: "private"}), kind, probe_id=probe)
            with self.assertRaisesRegex(RuntimeError, "wrong owner"):
                check(reply(errorCode="WRONG"), kind, probe_id=probe)
        proof = inspect.getsource(SMOKE["prove_selected_deb_browser_tabs"])
        order = ("((690, False, right,", "snapshot(710,", "snapshot(711,",
                 "prove_selected_deb_browser_close_tab(call,", "call(680,", "call(720,",
                 "call(724,", "call(678,", "call(681,", "call(679,", "call(683,", "call(677,",
                 "call(760,", '((766, "click"', "before_mask = tabs_witness(640)", "call(722,",
                 "call(673,", "tabs_witness(727) == before_mask", "call(646,")
        indexes = [proof.index(step) for step in order]
        self.assertEqual(indexes, sorted(indexes))
        self.assertIn("RELAI_INSTALLED_DEB_BROWSER_RESUME_OWNER_LOSS=", proof)


class DebOpenboxReadiness(unittest.TestCase):
    def setUp(self):
        self.now = 0
        self.wm = mock.Mock()
        self.wm.poll.return_value = None
        self.env = {"DISPLAY": ":99"}
        self.wait = SMOKE["wait_for_deb_openbox"]

    def advance(self, delay):
        self.now += delay

    def wait_with(self, run):
        return self.wait(self.wm, self.env, run=run, clock=lambda: self.now, sleep=self.advance)

    @staticmethod
    def reply(command, status=0, stdout="", stderr=""):
        return subprocess.CompletedProcess(command, status, stdout, stderr)

    def test_waits_for_openbox_and_client_list_past_old_poll_limit(self):
        def run(command, **kwargs):
            self.assertIs(kwargs["env"], self.env)
            self.assertGreater(kwargs["timeout"], 0)
            self.assertLessEqual(kwargs["timeout"], 10 - self.now)
            if command == ["wmctrl", "-m"]:
                return (self.reply(command, 1) if self.now < 3.5 else
                        self.reply(command, stdout="Name: Openbox\n"))
            self.assertEqual(command, ["wmctrl", "-lp"])
            if self.now < 4:
                return self.reply(command, 1, stderr="Cannot get client list properties.\n")
            return self.reply(command)
        self.wait_with(run)
        self.assertGreaterEqual(self.now, 4)
        self.assertLess(self.now, 10)

    def test_requires_the_held_child_and_exact_openbox_name(self):
        ready_elsewhere = mock.Mock(return_value=self.reply(["wmctrl", "-m"], stdout="Name: Other\n"))
        self.wm.poll.side_effect = [4]
        with self.assertRaisesRegex(RuntimeError, r"Openbox exited .*exit=4"):
            self.wait_with(ready_elsewhere)
        ready_elsewhere.assert_not_called()
        self.wm.poll.side_effect = None
        with self.assertRaisesRegex(RuntimeError, "unexpected window manager"):
            self.wait_with(ready_elsewhere)
        self.wm.poll.side_effect = [None, -9]
        ready_then_exits = mock.Mock(side_effect=[
            self.reply(["wmctrl", "-m"], stdout="Name: Openbox\n"),
            self.reply(["wmctrl", "-lp"]),
        ])
        with self.assertRaisesRegex(RuntimeError, r"Openbox exited .*exit=-9"):
            self.wait_with(ready_then_exits)

    def test_client_list_never_available_and_hanging_probe_fail_closed(self):
        def no_list(command, **kwargs):
            if command == ["wmctrl", "-m"]:
                return self.reply(command, stdout="Name: Openbox\n")
            return self.reply(command, 1, stderr="Cannot get client list properties.\n")
        with self.assertRaisesRegex(RuntimeError, r"timed out .*stage=client-list"):
            self.wait_with(no_list)
        self.assertEqual(self.now, 10)
        self.now = 0

        def hang(command, **kwargs):
            self.advance(kwargs["timeout"])
            raise subprocess.TimeoutExpired(command, kwargs["timeout"], stderr=b"not-public")
        with self.assertRaisesRegex(RuntimeError, r"probe timed out .*stage=manager-name") as caught:
            self.wait_with(hang)
        self.assertEqual(self.now, 10)
        self.assertNotIn("not-public", str(caught.exception))

    def test_unexpected_client_list_error_is_not_a_startup_retry(self):
        run = mock.Mock(side_effect=[
            self.reply(["wmctrl", "-m"], stdout="Name: Openbox\n"),
            self.reply(["wmctrl", "-lp"], 2, stderr="private display diagnostic"),
        ])
        with self.assertRaisesRegex(RuntimeError, r"client-list probe failed .*exit=2") as caught:
            self.wait_with(run)
        self.assertNotIn("private display diagnostic", str(caught.exception))
        self.assertEqual(run.call_count, 2)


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
        for relative in (*(PACKAGE[key] for key in ("LOCAL_BEARER_MODULE", "LOCAL_BEARER_CORE", "PUBLIC_CATALOG_MODULE",
                    "PUBLIC_CATALOG_RETIRED", "DASHBOARD_CATALOG_MODULE", "ELECTRON_PROJECT_BRIDGE", "ELECTRON_GIT_VERSION_BRIDGE",
                    "ELECTRON_UPDATER_VERSION_BRIDGE", "SYSTEM_GIT_VERSION_MODULE", "LOCAL_SETUP_HTTP_ENTRY", "DOCTOR_PRODUCT_UX",
                    "ELECTRON_IPC_CONTRACT", "OPEN_URI_OWNER", "OPEN_URI_RETIRED", "OPEN_URI_HOST",
                    "REVEAL_OWNER", "REVEAL_RETIRED", "REVEAL_HOST", "OPEN_PATH_OWNER", "OPEN_PATH_RETIRED",
                    "APPLICATION_OWNER", "APPLICATION_RETIRED", "DESKTOP_DISPATCH", "DESKTOP_PROJECT_HTTP_ACTIONS")),
                    *PACKAGE["DASHBOARD_CATALOG_CALLERS"],
                    *PACKAGE["NODE_LOCAL_SETUP_MODULES"], "src/localSetupClaim.js", *PACKAGE["NODE_CONNECTOR_PUBLISH"],
                    *PACKAGE["NODE_STDIO_MODULES"], *PACKAGE["NODE_STDIO_ENTRIES"],
                    *PACKAGE["SYSTEM_GIT_VERSION_CALLERS"], *PACKAGE["ELECTRON_CORE_DESKTOP"],
                    *PACKAGE["DEB_DASHBOARD_BOOTSTRAP_INPUTS"], *PACKAGE["DEB_ELECTRON_BROWSER_FILES"],
                    PACKAGE["DEB_BROWSER_RUNTIME"], PACKAGE["DEB_BROWSER_PROFILE"], PACKAGE["DEB_PLAYWRIGHT_BROWSER_DRIVER"],
                    PACKAGE["DEB_WINDOWS_UIA"]):
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            data = (ROOT / relative).read_bytes()
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        for relative in REMOVED:
            data = b"\0asm\1\0\0\0" if relative == PROJECTION else (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        skills = PACKAGE["SKILL_DISCOVERY"]
        skill_bytes = (ROOT / skills).read_bytes()
        (self.stage / skills).write_bytes(skill_bytes)
        self.receipt["files"].append({"path": skills, "bytes": len(skill_bytes),
            "sha256": hashlib.sha256(skill_bytes).hexdigest(), "executable": False})
        self.original_effects = {}
        for relative in (*EFFECT_PATHS, *EXEC_PATHS):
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

    def test_clean_candidate_runtime_preserves_nested_budgets(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        workflow = (ROOT / ".github/workflows/rust-native-desktop-package.yml").read_text()
        apt = re.findall(r"(?m)^    apt_phase ([a-z-]+) ([0-9]+[ms]) ", runtime)
        phases = re.findall(r"(?m)^runtime_phase ([a-z-]+) ([0-9]+[ms]) ", runtime)
        self.assertEqual(apt, [
            ("signed-index-update", "4m"), ("declared-download", "45m"),
            ("declared-install", "2m"), ("display-download", "595s"), ("display-install", "1m"),
        ])
        self.assertEqual(phases, [("image-build", "67m"), ("installed-smoke", "4m")])
        job = workflow.split("\n  debian-candidate:\n", 1)[1]
        step = job.split("- name: Verify exact Debian candidate on a clean Ubuntu runtime without the SDK\n", 1)[1]
        job_minutes = re.findall(r"(?m)^    timeout-minutes: ([0-9]+)$", job)
        step_minutes = re.findall(r"\A        timeout-minutes: ([0-9]+)\n", step)
        self.assertEqual((job_minutes, step_minutes), (["110"], ["74"]))

        def seconds(value):
            return int(value[:-1]) * {"s": 1, "m": 60}[value[-1]]

        image, smoke = (seconds(value) for _, value in phases)
        clean = int(step_minutes[0]) * 60
        # Allow at least three minutes at each boundary for container setup/cleanup.
        # The exact signed-record prefetch comes out of the existing display
        # allocation; it does not extend the image or job budgets.
        prefetch = re.search(r"timeout --kill-after=([0-9]+s) ([0-9]+s) /usr/lib/apt/apt-helper", runtime)
        self.assertIsNotNone(prefetch)
        attempts = re.search(r"for gi_attempt in ([0-9 ]+); do", runtime)
        self.assertIsNotNone(attempts)
        self.assertEqual(attempts[1].split(), ["1", "2"])
        display = len(attempts[1].split()) * sum(seconds(value) for value in prefetch.groups())
        display += seconds(dict(apt)["display-download"]) + 5  # existing APT kill grace
        self.assertEqual(display, 12 * 60)
        self.assertGreaterEqual(image - sum(seconds(value) for name, value in apt if name != "display-download") - display, 180)
        start = runtime.index("gi_index=$(apt-cache show")
        end = runtime.index("    apt_phase display-download", start)
        acquisition = runtime[start:end]
        self.assertLess(runtime.index("RELAI_DEB_PINNED_INDEX"), start)
        for operation in ('"SHA256: $gi_sha"', 'Acquire::https::No-Cache=true',
                          'download-file "$origin$gi_pool" "$gi_partial" "SHA256:$gi_sha"',
                          'sha256sum --check --strict', 'mv -T -- "$gi_partial" "$gi_cache"'):
            self.assertIn(operation, acquisition)
        self.assertNotRegex(acquisition, r"(?i)(allow.unauthenticated|trusted=yes|verify-peer=false)")
        self.assertGreaterEqual(clean - image - smoke, 180)
        # Earlier separate package and ownership proof steps took about 28 minutes.
        self.assertGreaterEqual(int(job_minutes[0]) - int(step_minutes[0]), 35)

    def test_clean_runner_mirror_preserves_daemon_settings_and_pinned_source(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        self.assertIn("${GITHUB_JOB:-} != debian-candidate", runtime)
        self.assertIn("DOCKER_HOST=unix:///var/run/docker.sock", runtime)
        self.assertIn('DOCKER_CONFIG="$work/docker-client"', runtime)
        self.assertIn('"/usr/bin/dockerd", "--validate", "--config-file", pending', runtime)
        self.assertLess(runtime.index('"--validate"'), runtime.index("os.replace(pending, target)"))
        self.assertIn("FROM docker.io/library/ubuntu@sha256:b7521181b30c566b297c6b60a0a59124213353c05552c67c76285ffef2866486", runtime)
        self.assertNotIn("FROM mirror.gcr.io", runtime)

        # Run only the pure JSON transform. Never read or modify a host daemon.
        program = runtime.split("<<'MIRROR'\n", 1)[1].split("\nMIRROR", 1)[0]
        ast.parse(program)
        scope = {"json": json}
        exec(program[program.index("def distinct("):program.index("target = Path(")], scope)
        merge = scope["with_mirror"]
        mirror = "https://mirror.gcr.io"
        original = {"features": {"buildkit": True}, "log-opts": {"max-size": "10m"},
                    "registry-mirrors": ["https://a.invalid", mirror + "/", "https://b.invalid", mirror]}
        merged = json.loads(merge(json.dumps(original)))
        self.assertEqual(merged, {**original, "registry-mirrors": [mirror, "https://a.invalid", "https://b.invalid"]})
        self.assertEqual(json.loads(merge(json.dumps(merged))), merged)
        self.assertEqual(json.loads(merge("{}")), {"registry-mirrors": [mirror]})
        for invalid in ('{"registry-mirrors":null}', '{"registry-mirrors":[0]}',
                        '{"registry-mirrors":{},"registry-mirrors":[]}', 'not json'):
            with self.assertRaises(ValueError):
                merge(invalid)

        # Exercise the real state check and bounded setup with inert command stubs.
        guarded = runtime[runtime.index("mirror_state()"):runtime.index('install -Dm644 "$1"')]
        stub = r"""
timeout() {
    shift 2
    case "$1 $2" in
      'docker info') if [[ -e restarted ]]; then echo "$after"; else echo "$before"; fi ;;
      'sudo -n')
        case "$3" in
          /usr/bin/python3) cat >/dev/null; touch merged ;;
          /usr/bin/systemctl) [[ -f merged ]] || exit 42; touch restarted ;;
          *) exit 43 ;;
        esac ;;
      *) exit 44 ;;
    esac
}
"""
        for before, after, success, changed in (
            ([mirror + "/"], [], True, False), ([], [mirror], True, True),
            (None, [mirror + "/"], True, True), (["https://a.invalid", mirror], [mirror], True, True),
            ([], [], False, True), ({"unexpected": "private-value"}, [], False, False),
        ):
            with self.subTest(before=before, after=after), tempfile.TemporaryDirectory() as tmp:
                result = subprocess.run(["bash", "-euo", "pipefail", "-c", stub + guarded], cwd=tmp,
                                        env={**os.environ, "before": json.dumps(before), "after": json.dumps(after)},
                                        timeout=5, capture_output=True)
                self.assertEqual(result.returncode == 0, success, result.stderr)
                self.assertEqual((Path(tmp) / "restarted").exists(), changed)
                self.assertNotIn(b"private-value", result.stdout + result.stderr)

    def test_clean_build_retries_only_the_exact_ubuntu_metadata_throttle(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        helpers = runtime[runtime.index("base_metadata_throttled()"):runtime.index("trap cleanup EXIT")]
        recipe = runtime.split("<<'DOCKERFILE'\n", 1)[1].split("\nDOCKERFILE", 1)[0] + "\n"
        comment, source = recipe.splitlines()[:2]
        ref = source.removeprefix("FROM ")
        reason = ("failed to authorize: failed to fetch oauth token: unexpected status from POST request to "
                  "https://auth.docker.io/token: 429 Too Many Requests: too many failed login attempts for username or IP address")
        summary = f"ERROR: failed to build: failed to solve: {ref}: failed to resolve source metadata for {ref}: {reason}"
        throttle = "\n".join((
            '#0 building with "default" instance using docker driver', "",
            "#1 [internal] load build definition from Dockerfile", "#1 transferring dockerfile: 12.67kB done",
            "#1 DONE 0.0s", "", f"#2 [internal] load metadata for {ref}", "#2 ...", "",
            "#3 [auth] library/ubuntu:pull token for registry-1.docker.io", "#3 DONE 0.0s", "",
            "#4 [auth] library/ubuntu:pull token for registry-1.docker.io", "#4 DONE 0.0s", "",
            f"#2 [internal] load metadata for {ref}", f"#2 ERROR: {reason}", "------",
            f" > [internal] load metadata for {ref}:", "------", "Dockerfile:2", "--------------------",
            f"   1 |     {comment}", f"   2 | >>> FROM {ref}", "   3 |     ARG ARCHIVE_SHA",
            "   4 |     ARG DESKTOP_SHA", "--------------------", summary, "",
        ))
        runner = helpers + """
first_status=$1 second_status=$2
docker() {
  local n
  n=$(wc -l < calls)
  printf '%s\n' "$*" >> calls
  cat >"recipe.$n"
  if ((n == 0)); then cat first; return "$first_status"; fi
  if ((second_status != 0)); then cat first; fi
  return "$second_status"
}
sleep() { printf '%s\n' "$*" >> delays; }
build_with_metadata_retry Dockerfile log 'fixture-archive' docker build --no-cache -f - fixture
"""
        for label, log, first, second, calls, status in (
            ("exact OAuth 429", throttle, 1, 0, 2, 0),
            ("exhausted", throttle, 1, 1, 2, 1),
            ("preexisting success", "#5 [1/1] RUN apt-get install\n", 0, 1, 1, 0),
            ("RUN may have started", "#5 [1/1] RUN apt-get install\n" + throttle, 1, 0, 1, 1),
            ("mixed phase after metadata", throttle + "#5 [internal] load build context\n", 1, 0, 1, 1),
            ("unauthorized", throttle.replace("429 Too Many Requests", "401 Unauthorized"), 1, 0, 1, 1),
            ("unrelated 429", throttle.replace("https://auth.docker.io/token", "https://snapshot.ubuntu.com/"), 1, 0, 1, 1),
            ("unrelated digest", throttle.replace(ref, ref[:-1] + "0"), 1, 0, 1, 1),
            ("ambiguous summary", throttle.replace(summary, "ERROR: failed to build"), 1, 0, 1, 1),
            ("overlong transcript", throttle + "\n" * 16384, 1, 0, 1, 1),
            ("outer timeout", throttle, 124, 0, 1, 124),
        ):
            with self.subTest(label=label), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "first").write_text(log)
                (root / "calls").touch()
                (root / "delays").touch()
                result = subprocess.run(["bash", "-euo", "pipefail", "-c", runner, "bash", str(first), str(second)],
                                        input=recipe, text=True, capture_output=True, cwd=root, timeout=5, check=False)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertEqual((root / "calls").read_text().splitlines(), ["build --no-cache -f - fixture"] * calls)
                self.assertEqual((root / "delays").read_text().splitlines(), ["60"] if calls == 2 else [])
                self.assertEqual(result.stdout.count("RELAI_DEB_CLEAN_RUNTIME_RETRY "), calls - 1)
                for n in range(calls):
                    self.assertEqual((root / f"recipe.{n}").read_text(), recipe)

    def test_clean_snapshot_local_archive_is_verified_before_cache_publication(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        start = runtime.index("    stage_declared_local_archive()")
        end = runtime.index("    download_declared_snapshot()", start)
        definitions = runtime[start:end].replace(" \\\n", " ")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            local = root / "relai-native.deb"
            local.write_bytes(b"exact locally built archive")
            local.chmod(0o444)
            digest = hashlib.sha256(local.read_bytes()).hexdigest()
            cache = root / "archives"
            partial = cache / "partial"
            partial.mkdir(parents=True)
            target = cache / "relai-mcp-native-cutover_1.3.0~native2_amd64.deb"

            def stage(expected):
                return subprocess.run(["bash", "-euo", "pipefail", "-c",
                                       definitions + 'stage_declared_local_archive "$@"', "bash",
                                       str(local), str(target), expected],
                                      capture_output=True, timeout=5, check=False)

            self.assertNotEqual(stage("0" * 64).returncode, 0)
            self.assertFalse(target.exists())
            self.assertEqual(list(partial.iterdir()), [])
            target.symlink_to(root / "absent")
            self.assertNotEqual(stage(digest).returncode, 0)
            self.assertTrue(target.is_symlink())
            target.unlink()
            target.write_bytes(b"preexisting cache entry")
            self.assertNotEqual(stage(digest).returncode, 0)
            self.assertEqual(target.read_bytes(), b"preexisting cache entry")
            target.unlink()
            result = stage(digest)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(target.read_bytes(), local.read_bytes())
            self.assertEqual(target.stat().st_mode & 0o777, 0o444)
            self.assertEqual(list(partial.iterdir()), [])

    def test_clean_snapshot_declared_plan_is_complete_before_any_fetch(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        start = runtime.index("    parse_declared_snapshot_plan()")
        end = runtime.index("    fetch_declared_snapshot_file()", start)
        definitions = runtime[start:end].replace(" \\\n", " ")
        origin = "https://snapshot.ubuntu.com/ubuntu/20261205T000000Z/"
        local = "'file:/tmp/relai-native.deb' relai-mcp-native-cutover_1.3.0~native2_amd64.deb 100 "
        sha = "SHA256:" + "a" * 64
        remote = f"'{origin}pool/main/a/alpha/alpha_1_amd64.deb' alpha_1_amd64.deb 123 {sha}"
        alternative = f"'{origin}pool/universe/b/beta/beta_1_all.deb' beta_1_all.deb 7 {sha}"
        # These are the literal encoded APT 2.8.4 rows from the pinned
        # signed Noble dependency solve, not hand-normalized archive URLs.
        encoded = (
            ("pool/main/a/argon2/libargon2-1_0%7e20190702%2bdfsg-4build1_amd64.deb",
             "libargon2-1_0~20190702+dfsg-4build1_amd64.deb", "20824",
             "SHA256:e2c50cb5c50ca598585397f4d4ce43e6f0b5e3ddc212c23b30bdb34ca4a61f66"),
            ("pool/main/g/gtk%2b3.0/gtk-update-icon-cache_3.24.41-4ubuntu1.3_amd64.deb",
             "gtk-update-icon-cache_3.24.41-4ubuntu1.3_amd64.deb", "51898",
             "SHA256:bd59cdd3d08524cfbf291efa5f9bed68916375e89476cc04ac5af515eb10e33c"),
        )
        encoded_rows = tuple(f"'{origin}{path}' {name} {size} {digest}" for path, name, size, digest in encoded)
        def call(plan):
            return subprocess.run(["bash", "-euo", "pipefail", "-c",
                                   definitions + 'parse_declared_snapshot_plan "$@"', "bash",
                                   plan, origin, "relai-mcp-native-cutover_1.3.0~native2_amd64.deb", "100"],
                                  capture_output=True, timeout=5, check=False)
        valid = call("\n".join((local, remote, alternative)))
        self.assertEqual(valid.returncode, 0, valid.stderr)
        rows = valid.stdout.split(b"\0")
        self.assertEqual(rows[1:4], [b"alpha_1_amd64.deb", b"123", sha.encode()])
        self.assertEqual(rows[5:8], [b"beta_1_all.deb", b"7", sha.encode()])
        self.assertEqual(len(rows), 9)
        signed = call("\n".join((local, *encoded_rows)))
        self.assertEqual(signed.returncode, 0, signed.stderr)
        expected = [field.encode() for path, name, size, digest in encoded
                    for field in (origin + path, name, size, digest)]
        self.assertEqual(signed.stdout.split(b"\0"), [*expected, b""])
        for malformed in (
            (remote,), (local, local, remote), (local, remote, remote),
            (local, remote, remote.replace("/a/alpha/", "/b/beta/")),
            (local, remote, remote.replace("' alpha_1", "' other_1")),
            (local, remote, alternative.replace("snapshot.ubuntu.com/", "example.invalid/")),
            (local, remote, alternative.replace("pool/universe", "pool/../universe")),
            (local, remote, alternative.replace("/beta_1_", "/beta%2f_")),
            (local, remote, alternative.replace("SHA256:", "MD5Sum:")),
            (local, remote, encoded_rows[0].rsplit(" ", 1)[0] + " "),
            (local, remote, encoded_rows[0].replace("%7e", "%2f")),
            (local, remote, encoded_rows[0].replace("%7e", "%257e")),
            (local, remote, encoded_rows[1].replace("gtk%2b3.0/", "gtk%2f3.0/")),
            (local, remote, encoded_rows[1].replace("gtk%2b3.0/", "gtk%252b3.0/")),
            (local, remote, encoded_rows[1].replace("gtk%2b3.0/", "gtk%7e3.0/")),
            (local, remote, encoded_rows[1].replace("gtk%2b3.0/", "../")),
            (local, remote, encoded_rows[1].replace("gtk%2b3.0/", "%2e%2e/")),
            (local, remote, encoded_rows[1].replace("gtk%2b3.0/", "gtk@3.0/")),
            (local, remote, alternative.replace(" 7 ", " 67108865 ")),
            (local, remote, "Unexpected extra line"),
            (local.replace(" 100 ", " 99 "), remote),
            (local.rstrip() + " " + sha, remote),
            (local, *(remote.replace("alpha", f"alpha{i}").replace(" 123 ", " 60000000 ") for i in range(7))),
            (local, *(remote.replace("alpha", f"alpha{i}") for i in range(385))),
        ):
            refused = call("\n".join(malformed))
            self.assertNotEqual(refused.returncode, 0, malformed[:3])
            self.assertEqual(refused.stdout, b"", "a failed plan must emit no worker input")

    def test_clean_snapshot_declared_fetch_retries_only_transport_and_verifies_cache_bytes(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        self.assertEqual(runtime.count("Acquire::https::No-Cache=false"), 1)
        start = runtime.index("    fetch_declared_snapshot_file()")
        end = runtime.index("    download_declared_snapshot()", start)
        definitions = runtime[start:end].replace(" \\\n", " ").replace("/var/cache/apt/archives", "$PWD")
        stub = r"""
timeout() {
    local path=${@: -2:1}
    [[ " $* " == *" -o Acquire::https::No-Cache=false "* &&
        " $* " != *" -o Acquire::https::No-Cache=true "* ]] || return 97
    [[ ! -e "$path" && ! -L "$path" ]] || return 98
    printf '%s\n' "${path##*/}" >>attempts
    case "$CASE:$path" in
        timeout:*.relai-1|terminal-*:*.relai-1) printf partial >"$path"; return 124 ;;
        temporary:*.relai-1|terminal-*:*.relai-2|terminal-503:*.relai-3)
            echo '  503  Service Unavailable [IP: 127.0.0.1 443]'; return 100 ;;
        corruption:*|terminal-hash:*.relai-3)
            printf '  503  Service Unavailable\nHash Sum mismatch\nprivate apt transcript\n'; return 100 ;;
        terminal-other:*.relai-3) echo '  503  Service Unavailable private apt transcript'; return 100 ;;
        log-limit:*.relai-1) printf '%16384s\n' 'private apt transcript'; echo '  503  Service Unavailable'; return 100 ;;
        apparent:*) printf corrupt! >"$path"; return 0 ;;
        short:*) printf verifie >"$path"; return 0 ;;
        size:*) printf 'verified+' >"$path"; return 0 ;;
        *) printf verified >"$path"; return 0 ;;
    esac
}
sleep() { :; }
sha=$(printf verified | sha256sum | cut -d' ' -f1)
fetch_declared_snapshot_file https://snapshot.ubuntu.com/fixture fixture.deb 8 "SHA256:$sha"
"""
        deadline = (124, "deadline", "short")
        unavailable = (100, "http-503", "absent")
        integrity = (100, "integrity", "absent")
        for case, success, attempts, events in (
            ("direct", True, 1, ()), ("timeout", True, 2, (deadline,)), ("temporary", True, 2, (unavailable,)),
            ("corruption", False, 1, (integrity,)), ("apparent", False, 1, ()),
            ("short", False, 1, ()), ("size", False, 1, ()),
            ("terminal-503", False, 3, (deadline, unavailable, unavailable)),
            ("terminal-hash", False, 3, (deadline, unavailable, integrity)),
            ("terminal-other", False, 3, (deadline, unavailable, (100, "other", "absent"))),
            ("log-limit", True, 2, ((100, "log-limit", "absent"),)),
        ):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "partial").mkdir()
                r = subprocess.run(["bash", "-euo", "pipefail", "-c", definitions + stub],
                                   cwd=root, env={**os.environ, "CASE": case}, capture_output=True,
                                   timeout=5, check=False)
                self.assertEqual(r.returncode == 0, success, r.stderr)
                self.assertEqual((root / "attempts").read_text().splitlines(),
                                 [f"fixture.deb.relai-{i}" for i in range(1, attempts + 1)])
                self.assertEqual(r.stdout, b"")
                self.assertEqual(r.stderr.decode("ascii").splitlines(), [
                    f"RELAI_DEB_APT_ARCHIVE_FAILED package=fixture.deb attempt={i} "
                    f"exit={status} cause={cause} retained={retained}"
                    for i, (status, cause, retained) in enumerate(events, 1)
                ])
                if success:
                    self.assertEqual((root / "fixture.deb").read_bytes(), b"verified")
                    self.assertEqual(list((root / "partial").iterdir()), [])
                else:
                    self.assertFalse((root / "fixture.deb").exists())

    def test_clean_snapshot_gateway_retry_requires_complete_matching_apt_error(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        start = runtime.index("    declared_snapshot_carrier()")
        end = runtime.index("    stage_declared_local_archive()", start)
        definitions = runtime[start:end].replace(" \\\n", " ").replace("/var/cache/apt/archives", "$PWD")
        # APT 2.8.4 download-file with C.UTF-8 reports the exact URI twice.
        # Reuse an eligible 503 package to prove gateway failures cannot pick its carrier.
        name = "dbus-session-bus-common_1.14.10-4ubuntu4.1_all.deb"
        uri = "https://snapshot.ubuntu.com/ubuntu/20261205T000000Z/pool/main/d/dbus/" + name
        digest = "SHA256:aa88bf2f2107e7d948d0e01001b447fc6cae81b285a6e7daf33dcb62737de62f"
        def failure(status):
            reason = f"  {status} [IP: 185.125.190.96 443]"
            return f"Err:1 {uri}\n{reason}\nE: Failed to fetch {uri}{reason}\nE: Download Failed\n"

        gateway = failure("502  Bad Gateway")
        timeout = failure("504  Gateway Timeout")
        stub = r"""
timeout() {
    local path=${@: -2:1} request=${@: -3:1}
    [[ ! -e "$path" && ! -L "$path" ]] || return 98
    printf '%s %s\n' "$request" "${path##*.}" >>attempts
    if [[ "$path" == *.relai-1 || "$CASE" == terminal ]]; then
        case "$CASE" in
            partial) printf x >"$path" ;;
            failed) ln -s missing "$path.FAILED" ;;
        esac
        cat response; return 100
    fi
    if [[ "$CASE" == corrupt ]]; then printf corrupt! >"$path"; else printf verified >"$path"; fi
}
sleep() { :; }
fetch_declared_snapshot_file "$@"
"""
        for case, response, count, cause in (
            ("recovered", gateway, 2, "http-502"), ("recovered", timeout, 2, "http-504"),
            ("terminal", timeout, 3, "http-504"), ("corrupt", gateway, 2, "http-502"),
            ("partial", gateway, 1, "other"), ("failed", gateway, 1, "other"),
            ("truncated", gateway.rstrip(), 1, "other"), ("nul", gateway.replace("Bad", "B\0ad"), 1, "other"),
            ("unclosed-nul", gateway.rstrip().replace("\n", "\0\n", 1), 1, "other"),
            ("tls", gateway + "E: Certificate verification failed\n", 1, "other"),
            ("denied", gateway + "E: Permission denied: PRIVATE_SENTINEL\n", 1, "other"),
            ("path", gateway.replace(uri, uri + ".different", 1), 1, "other"),
            ("mismatch", gateway.replace("502  Bad Gateway", "504  Gateway Timeout", 1), 1, "other"),
            ("wrong-port", gateway.replace(" 443]", " 80]"), 1, "other"),
            ("conflict", gateway + timeout, 1, "other"),
            ("integrity", gateway + "Hash Sum mismatch\n", 1, "integrity"),
            ("oversized", gateway + ("x" * 16384), 1, "log-limit"),
            ("auth", failure("401  Unauthorized"), 1, "other"),
            ("forbidden", failure("403  Forbidden"), 1, "other"),
            ("missing", failure("404  Not Found"), 1, "other"),
            ("throttled", failure("429  Too Many Requests"), 1, "other"),
        ):
            with self.subTest(case=case, cause=cause), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "partial").mkdir()
                (root / "response").write_bytes(response.encode())
                size, sha = ("80550", digest) if case == "terminal" else ("8", "SHA256:" + hashlib.sha256(b"verified").hexdigest())
                r = subprocess.run(["bash", "-euo", "pipefail", "-c", definitions + stub, "bash", uri, name, size, sha],
                                   cwd=root, env={**os.environ, "CASE": case}, capture_output=True, timeout=5, check=False)
                self.assertEqual(r.returncode == 0, case == "recovered", r.stderr)
                self.assertEqual((root / "attempts").read_text().splitlines(),
                                 [f"{uri} relai-{i}" for i in range(1, count + 1)])
                self.assertEqual(r.stdout, b"")
                retained = "short" if case == "partial" else "absent"
                self.assertEqual(r.stderr.decode().splitlines(), [
                    f"RELAI_DEB_APT_ARCHIVE_FAILED package={name} attempt={i} exit=100 cause={cause} retained={retained}"
                    for i in range(1, 4 if case == "terminal" else 2)
                ])
                if case == "recovered":
                    self.assertEqual((root / name).read_bytes(), b"verified")
                    self.assertEqual(list((root / "partial").iterdir()), [])
                else:
                    self.assertFalse((root / name).exists())

    def test_clean_snapshot_uses_exact_carrier_only_after_two_empty_snapshot_503s(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        start = runtime.index("    declared_snapshot_carrier()")
        end = runtime.index("    stage_declared_local_archive()", start)
        definitions = runtime[start:end].replace(" \\\n", " ").replace("/var/cache/apt/archives", "$PWD")
        base = "https://snapshot.ubuntu.com/ubuntu/20261205T000000Z/pool"
        librarian = "https://launchpadlibrarian.net"
        dbus = "dbus-session-bus-common_1.14.10-4ubuntu4.1_all.deb"
        systemd = "systemd-dev_255.4-1ubuntu8.19_all.deb"
        records = (
            (f"{base}/main/d/dbus/{dbus}", dbus, "80550",
             "SHA256:aa88bf2f2107e7d948d0e01001b447fc6cae81b285a6e7daf33dcb62737de62f",
             f"{librarian}/742976066/{dbus}"),
            (f"{base}/main/s/systemd/{systemd}", systemd, "107504",
             "SHA256:f476e942684b1dc5a17ddfc5f375047bcdfe50f9ef57a43dcd74a18c93906622",
             f"{librarian}/883780410/{systemd}"),
        )
        def shell(command, args, **kwargs):
            return subprocess.run(["bash", "-euo", "pipefail", "-c", command, "bash", *args],
                                  capture_output=True, timeout=5, check=False, **kwargs)

        for uri, name, size, sha, carrier in records:
            exact = (uri, name, size, sha)
            lookup = definitions + 'declared_snapshot_carrier "$@"'
            selected = shell(lookup, (*exact, "empty-503"))
            rejected = shell(lookup, (*exact, "short-deadline"))
            self.assertEqual((rejected.returncode, rejected.stdout, rejected.stderr), (1, b"", b""))
            self.assertEqual((selected.returncode, selected.stdout, selected.stderr), (0, carrier.encode(), b""))
            for mismatch in (
                (uri.replace("20261205", "20261206"), name, size, sha),
                (uri.replace("snapshot.ubuntu.com", "archive.ubuntu.com"), name, size, sha),
                (uri.replace("/main/", "/universe/"), name, size, sha),
                (uri + "?download=1", name, size, sha),
                (uri, name + ".other", size, sha),
                (uri, name, str(int(size) + 1), sha),
                (uri, name, size, "SHA256:" + "a" * 64),
            ):
                denied = shell(lookup, (*mismatch, "empty-503"))
                self.assertNotEqual(denied.returncode, 0, mismatch)
                self.assertEqual((denied.stdout, denied.stderr), (b"", b""))

        # Keep the sealed production mapping tested above; give the same real
        # fetch and publication guards a disposable body and its own SHA/size.
        uri, name, size, sha, carrier = records[0]
        digest = "SHA256:" + hashlib.sha256(b"verified").hexdigest()
        body = definitions.replace(f"{size} {sha}", f"8 {digest}")
        stub = r'''
timeout() {
    local uri=${@: -3:1} path=${@: -2:1} attempt
    attempt=${path##*-}
    printf '%s\n' "$uri" >>attempts
    if [[ "$uri" == "$expected_carrier" ]]; then
        [[ "$attempt" == 3 && " $* " == *" -o Acquire::https::AllowRedirect=false "* ]] || return 97
        case "$CASE" in
            redirect) echo '  303  See Other PRIVATE_SENTINEL'; return 100 ;;
            corrupt) printf corrupt! >"$path"; return 0 ;;
            short) printf verifie >"$path"; return 0 ;;
            oversized) printf 'verified+' >"$path"; return 0 ;;
            *) printf verified >"$path"; return 0 ;;
        esac
    fi
    [[ "$uri" == "$expected_uri" ]] || return 96
    ((attempt < 3)) || { echo '  503  Service Unavailable'; return 100; }
    case "$CASE:$attempt" in
        one-503:2) printf verified >"$path"; return 0 ;;
        deadline:1) return 124 ;;
        partial:2) printf fragment >"$path" ;;
        failed:2) printf fragment >"$path.FAILED" ;;
        dangling:2) ln -s absent "$path.FAILED" ;;
        hash:2) echo 'Hash Sum mismatch PRIVATE_SENTINEL' ;;
        ambiguous:2) echo '  404  Not Found' ;;
        duplicate:2) echo '  503  Service Unavailable' ;;
        oversized-log:2) printf '%17000s\n' 'PRIVATE_SENTINEL' ;;
    esac
    echo '  503  Service Unavailable [IP: 127.0.0.1 443]'
    return 100
}
sleep() { :; }
expected_uri=$1
expected_carrier=$5
fetch_declared_snapshot_file "$1" "$2" "$3" "$4"
'''
        for case, success, attempts in (
            ("one-503", True, [uri] * 2), ("valid", True, [uri, uri, carrier]),
            ("redirect", False, [uri, uri, carrier]), ("corrupt", False, [uri, uri, carrier]),
            ("short", False, [uri, uri, carrier]), ("oversized", False, [uri, uri, carrier]),
            ("hash", False, [uri] * 2), ("unknown-tuple", False, [uri] * 3),
            *((case, False, [uri] * 3) for case in (
                "deadline", "partial", "failed", "dangling", "ambiguous", "duplicate", "oversized-log",
            )),
        ):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "partial").mkdir()
                value = "SHA256:" + "c" * 64 if case == "unknown-tuple" else digest
                result = shell(body + stub, (uri, name, "8", value, carrier),
                               cwd=tmp, env={**os.environ, "CASE": case})
                self.assertEqual(result.returncode == 0, success, result.stderr)
                self.assertEqual((root / "attempts").read_text().splitlines(), attempts)
                self.assertEqual(result.stderr.count(b"source=canonical-librarian"), int(carrier in attempts))
                self.assertNotIn(b"PRIVATE_SENTINEL", result.stderr)
                if success:
                    self.assertEqual((root / name).read_bytes(), b"verified")
                    self.assertEqual(list((root / "partial").iterdir()), [])
                else:
                    self.assertFalse((root / name).exists())

    def test_clean_snapshot_uses_exact_carriers_only_after_two_short_deadlines(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        start = runtime.index("    declared_snapshot_carrier()")
        end = runtime.index("    stage_declared_local_archive()", start)
        definitions = runtime[start:end].replace(" \\\n", " ").replace("/var/cache/apt/archives", "$PWD")
        origin = "https://snapshot.ubuntu.com/ubuntu/20261205T000000Z/pool/main/"
        librarian = "https://launchpadlibrarian.net/"
        webkit = "libwebkit2gtk-4.1-0_2.52.6-0ubuntu0.24.04.2_amd64.deb"
        records = (
            (f"{origin}l/llvm-toolchain-20/libllvm20_20.1.2-0ubuntu1%7e24.04.3_amd64.deb",
             "libllvm20_1%3a20.1.2-0ubuntu1~24.04.3_amd64.deb", "30574382",
             "SHA256:f018e71c72c7a4742fb1aff9dc98b45586f42e6ea464d4918af7e3772b7f0658",
             f"{librarian}861041944/libllvm20_20.1.2-0ubuntu1~24.04.3_amd64.deb"),
            (f"{origin}w/webkit2gtk/{webkit}", webkit, "25528614",
             "SHA256:0f0278776be4250283a2120e849f9d0d856d5f3e45e886e2ced92fa93f58a969",
             f"{librarian}883816542/{webkit}"),
        )
        for uri, name, size, sha, carrier in records:
            with self.subTest(package=name):
                self.check_short_deadline_carrier(definitions, uri, name, size, sha, carrier)

    def check_short_deadline_carrier(self, definitions, uri, name, size, sha, carrier):
        def shell(command, args, **kwargs):
            return subprocess.run(["bash", "-euo", "pipefail", "-c", command, "bash", *args],
                                  capture_output=True, timeout=5, check=False, **kwargs)

        lookup = definitions + 'declared_snapshot_carrier "$@"'
        exact = (uri, name, size, sha)
        selected = shell(lookup, (*exact, "short-deadline"))
        self.assertEqual((selected.returncode, selected.stdout, selected.stderr), (0, carrier.encode(), b""))
        for mismatch in (
            (*exact, "empty-503"),
            (uri.replace("20261205", "20261206"), name, size, sha, "short-deadline"),
            (uri.replace("/pool/main/", "/pool/universe/"), name, size, sha, "short-deadline"),
            (uri + "?download=1", name, size, sha, "short-deadline"),
            (uri, name.replace("_amd64.deb", "_all.deb"), size, sha, "short-deadline"),
            *(((uri.replace("%7e", "~"), name, size, sha, "short-deadline"),) if "%7e" in uri else ()),
            *(((uri, name.replace("%3a", ":"), size, sha, "short-deadline"),) if "%3a" in name else ()),
            (uri, name, str(int(size) + 1), sha, "short-deadline"),
            (uri, name, size, "SHA256:" + "a" * 64, "short-deadline"),
        ):
            rejected = shell(lookup, mismatch)
            self.assertEqual((rejected.returncode, rejected.stdout, rejected.stderr), (1, b"", b""))

        # Exercise the actual carrier selection and final size/SHA check on
        # synthetic bytes, not a live download or the production package cache.
        digest = "SHA256:" + hashlib.sha256(b"verified").hexdigest()
        fixture = definitions.replace(f"{size} {sha}", f"8 {digest}")
        stub = r'''
timeout() {
    local uri=${@: -3:1} path=${@: -2:1} attempt
    attempt=${path##*-}
    [[ "$1 $2 $3" == '--foreground --kill-after=5s 75s' ]] || return 98
    [[ ! -e "$path" && ! -L "$path" && ! -e "$path.FAILED" && ! -L "$path.FAILED" ]] || return 98
    printf '%s\n' "$uri" >>attempts
    if [[ "$uri" == "$expected_carrier" ]]; then
        [[ "$attempt" == 3 && " $* " == *" -o Acquire::https::AllowRedirect=false "* ]] || return 97
        case "$CASE" in
            redirect) echo '  303  See Other PRIVATE_SENTINEL'; return 100 ;;
            corrupt) printf corrupt! >"$path"; return 0 ;;
            short) printf verifie >"$path"; return 0 ;;
            oversized) printf verified+ >"$path"; return 0 ;;
            *) printf verified >"$path"; return 0 ;;
        esac
    fi
    [[ "$uri" == "$expected_uri" && " $* " != *" -o Acquire::https::AllowRedirect=false "* ]] || return 96
    ((attempt < 3)) || return 124
    case "$CASE:$attempt" in
        two-503:*|mixed:2) echo '  503  Service Unavailable'; return 100 ;;
        snapshot-recovered:2) printf verified >"$path"; return 0 ;;
        http-status:2) echo '  503  Service Unavailable PRIVATE_SENTINEL' ;;
        corrupt-log:2) echo 'Hash Sum mismatch PRIVATE_SENTINEL' ;;
        oversized-log:2) printf '%17000s\n' 'PRIVATE_SENTINEL' ;;
        failed:2) printf corrupt >"$path.FAILED" ;;
        dangling:2) ln -s absent "$path.FAILED" ;;
        empty:2) : >"$path"; return 124 ;;
    esac
    printf partial >"$path"
    return 124
}
sleep() { :; }
expected_uri=$1
expected_carrier=$5
fetch_declared_snapshot_file "$1" "$2" "$3" "$4"
'''
        for case, success, attempts in (
            ("exact", True, [uri, uri, carrier]), ("redirect", False, [uri, uri, carrier]),
            ("snapshot-recovered", True, [uri] * 2),
            ("corrupt", False, [uri, uri, carrier]), ("short", False, [uri, uri, carrier]),
            ("oversized", False, [uri, uri, carrier]), ("corrupt-log", False, [uri] * 2),
            *((case, False, [uri] * 3) for case in (
                "unknown-tuple", "two-503", "mixed", "http-status", "oversized-log", "failed", "dangling", "empty",
            )),
        ):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "partial").mkdir()
                value = "SHA256:" + "c" * 64 if case == "unknown-tuple" else digest
                result = shell(fixture + stub, (uri, name, "8", value, carrier),
                               cwd=tmp, env={**os.environ, "CASE": case})
                self.assertEqual(result.returncode == 0, success, result.stderr)
                self.assertEqual((root / "attempts").read_text().splitlines(), attempts)
                self.assertEqual(result.stderr.count(b"source=canonical-librarian"), int(carrier in attempts))
                self.assertNotIn(b"PRIVATE_SENTINEL", result.stderr)
                if success:
                    self.assertEqual((root / name).read_bytes(), b"verified")
                    self.assertEqual(list((root / "partial").iterdir()), [])
                else:
                    self.assertFalse((root / name).exists())

    def test_clean_candidate_python_gi_only_retries_timeout_with_fresh_partial(self):
        runtime = (ROOT / "scripts/verify-native-desktop-linux-runtime.sh").read_text()
        start = runtime.index("    gi_cache=")
        end = runtime.index("    display=(xvfb", start)
        acquisition = runtime[start:end].replace("/var/cache/apt/archives", "$PWD")
        acquisition = acquisition.rstrip().removesuffix("\\")
        body = r"""
gi_name=fixture.deb
gi_sha=$(printf verified | sha256sum | cut -d ' ' -f1)
gi_pool=fixture.deb
origin=https://snapshot.ubuntu.com/ubuntu/20261205T000000Z/
ARCHIVE_SHA=fixture
snapshot=20261205T000000Z
timeout() {
    [[ "$1 $2 $3" == '--kill-after=5s 55s /usr/lib/apt/apt-helper' ]] || return 96
    destination=${@: -2:1}
    [[ ! -e "$destination" && ! -L "$destination" ]] || return 97
    printf '%s\n' "${destination##*/}" >> attempts
    case "$CASE:$destination" in
        timeout-then-success:*.attempt-1|timeout-twice:*)
            printf partial > "$destination"; return 124 ;;
        hash-error:*) return 100 ;;
        bogus-success:*) printf corrupt > "$destination" ;;
        *) printf verified > "$destination" ;;
    esac
}
"""
        cases = (
            ("success", 0, 1), ("timeout-then-success", 0, 2),
            ("timeout-twice", 124, 2), ("hash-error", 100, 1), ("bogus-success", 1, 1)
        )
        for name, status, attempts in cases:
            with self.subTest(name=name), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "partial").mkdir()
                result = subprocess.run(["bash", "-euo", "pipefail", "-c", body + acquisition],
                                        cwd=root, env={**os.environ, "CASE": name},
                                        capture_output=True, text=True, timeout=5, check=False)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertEqual((root / "attempts").read_text().splitlines(),
                                 [f"fixture.deb.attempt-{i}" for i in range(1, attempts + 1)])
                if status == 0:
                    self.assertEqual((root / "fixture.deb").read_bytes(), b"verified")
                    self.assertEqual(list((root / "partial").iterdir()), [])
                else:
                    self.assertFalse((root / "fixture.deb").exists())

    def test_candidate_workflow_selects_only_the_sealed_release_input(self):
        workflow = (ROOT / '.github/workflows/rust-native-desktop-package.yml').read_text()

        def package_commands(contents):
            return [line.strip() for line in contents.replace("\\\n", " ").splitlines()
                    if line.strip().startswith('/usr/bin/python3 scripts/package-native-desktop-linux.py ')]

        commands = package_commands(workflow)
        self.assertEqual(len(commands), 3)
        shipping = package_commands((ROOT / '.github/workflows/release.yml').read_text())
        self.assertEqual(len(shipping), 1)
        self.assertIn('--release ', shipping[0])
        self.assertNotIn('--installed-read-owner', workflow + shipping[0])
        # Same normal producer and options; only the three input/output paths differ.
        self.assertEqual(commands[2].split()[:-3], shipping[0].split()[:-3])
        self.assertTrue(commands[2].endswith('"$binary" "$mcp" "$release"'))
        self.assertTrue(all('--release' not in command for command in commands[:2]))
        self.assertIn("/usr/bin/python3 -B test/native-deb-read-ownership-unit.py", workflow)
        for dependency in ('src/**', 'scripts/packaged-read-sidecar.mjs',
                           'test/native-deb-read-ownership-unit.py', 'scripts/native-linux-deb-sbom.py'):
            self.assertIn("      - '" + dependency + "'", workflow)
        self.assertIn('scripts/verify-linux-native-deb-upgrade.py', workflow)
        self.assertIn('scripts/smoke-installed-native-desktop-linux.py --release-input', workflow)
        checksum = 'sha256sum "$release" > "$release.sha256"'
        inspect_input = '/usr/bin/python3 scripts/verify-linux-native-deb-upgrade.py --inspect --sbom-out'
        self.assertIn(inspect_input + ' "$deb.cdx.json" "$deb"', (ROOT / '.github/workflows/release.yml').read_text())
        inspect_input += ' "$release.cdx.json" "$release"'
        self.assertLess(workflow.index(checksum), workflow.index(inspect_input))
        self.assertLess(workflow.index(inspect_input), workflow.index('name: Prove the stock Debian package upgrades'))

        match = re.search(r"(?ms)^          /usr/bin/python3 - \"\$inspect\" <<'PY'\n"
                          r"(.*?)^          PY$", workflow)
        self.assertIsNotNone(match, 'The extracted declaration must be a mandatory candidate gate.')
        probe = textwrap.dedent(match.group(1))
        archive = self.root / 'candidate-archive'
        resources = archive / self.resource_root
        (resources / MODULE).parent.mkdir(parents=True)

        def observed():
            (resources / MODULE).write_bytes(self.module.read_bytes())
            (resources / 'relai-service-runtime.json').write_bytes(self.runtime.read_bytes())
            return subprocess.run([sys.executable, '-B', '-c', probe, str(archive)], cwd=ROOT,
                                  capture_output=True, text=True, check=False, timeout=15)

        self.assertNotEqual(observed().returncode, 0, 'An unselected candidate must fail before installation.')
        self.apply()
        admitted = observed()
        self.assertEqual(admitted.returncode, 0, admitted.stderr)
        record = json.loads(self.runtime.read_bytes())
        record['files'][0]['sha256'] = '0' * 64
        self.runtime.write_text(json.dumps(record))
        self.assertNotEqual(observed().returncode, 0, 'A selected but unsealed candidate must fail.')

    def test_withheld_candidate_runs_on_push_only_for_the_two_release_input_lifecycles(self):
        workflow = (ROOT / '.github/workflows/rust-native-desktop-package.yml').read_text()
        guard = 'proof_args=()\n          if [[ "$GITHUB_EVENT_NAME" == push ]]; then\n' \
                '            proof_args+=(--withheld-read-proof)\n          fi'
        self.assertEqual(workflow.count('--withheld-read-proof'), 2)
        self.assertEqual(workflow.count('"${proof_args[@]}"'), 2)
        for name, call in (
            ('Prove the stock Debian package upgrades in place before candidate installs',
             'scripts/verify-linux-native-deb-upgrade.py "${proof_args[@]}"'),
            ('Install and verify the exact native Debian release input on the disposable host',
             'scripts/smoke-installed-native-desktop-linux.py --release-input "${proof_args[@]}"'),
        ):
            body = workflow.split('- name: ' + name + '\n', 1)[1].split('      - name: ', 1)[0]
            self.assertLess(body.index(guard), body.index(call))
        # Execute only argument selection, not the verifier, installer or observer.
        for event, expected in (('push', '1:--withheld-read-proof'), ('workflow_dispatch', '0:')):
            result = subprocess.run(['bash', '-eu', '-c',
                guard + '\nprintf "%s:%s" "${#proof_args[@]}" "${proof_args[0]-}"'],
                env=dict(os.environ, GITHUB_EVENT_NAME=event), capture_output=True, text=True, check=True, timeout=5)
            self.assertEqual(result.stdout, expected)

    def test_candidate_rechecks_built_mcp_and_fresh_archive_bytes(self):
        workflow = (ROOT / '.github/workflows/rust-native-desktop-package.yml').read_text()
        checks = [line.strip() for line in workflow.splitlines()
                  if '| sha256sum --check --strict --status' in line]
        self.assertEqual(len(checks), 2)
        mcp = self.root / 'extract/usr/libexec/rel-ai-mcp-launcher/relai-mcp'
        mcp.parent.mkdir(parents=True)
        archive = self.root / 'candidate.deb'
        for command, variable, file in zip(checks, ('NORMAL_MCP_SHA', 'RELEASE_INPUT_SHA256'),
                                            (mcp, archive), strict=True):
            with self.subTest(digest=variable):
                original = b'bounded fixture for ' + variable.encode()
                file.write_bytes(original)
                env = dict(os.environ, inspect=str(self.root / 'extract'), release=str(archive))
                env[variable] = hashlib.sha256(original).hexdigest()
                def verify():
                    return subprocess.run(['bash', '-euo', 'pipefail', '-c', command], env=env,
                                          capture_output=True, check=False, timeout=5).returncode
                self.assertEqual(verify(), 0)
                file.write_bytes(bytes([original[0] ^ 1]) + original[1:])
                self.assertNotEqual(verify(), 0)
        fresh = workflow.split('name: Install and verify the exact native Debian release input', 1)[1]
        self.assertLess(fresh.index(checks[1]), fresh.index('sudo apt-get install'))
        self.assertIn('--archive "$release" --archive-extract "$RUNNER_TEMP/relai-native-release-input-inspect"', fresh)
        self.assertIn('sudo apt-get install --yes --no-install-recommends "$release"', fresh)
        self.assertIn('RELEASE_INPUT_SHA256=%s', workflow)

    def seed_search(self):
        selected = PACKAGE["selected_search_modules"]()
        projection = PACKAGE["SEARCH_RANKING"]
        semantic = PACKAGE["SEMANTIC_SEARCH_BRIDGE"]
        for relative in selected:
            source = b"\0asm\1\0\0\0" if relative == projection else (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(exist_ok=True, parents=True)
            file.write_bytes(source)
            self.receipt["files"].append({"path": relative, "bytes": len(source),
                "sha256": hashlib.sha256(source).hexdigest(), "executable": False})
        self.write_runtime()
        return selected, projection, semantic

    def test_selected_text_search_retains_semantic_and_reseals_only_its_owner(self):
        selected, projection, semantic = self.seed_search()
        module = PACKAGE["SEARCH_MODULE"]
        cwd = self.stage / projection
        cwd.write_bytes(b"invalid")
        apply = PACKAGE["apply_release_action_modules"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, selected)
        with self.assertRaisesRegex(SystemExit, "Unexpected staged Search projection"):
            apply(*args)
        self.assertEqual((self.stage / module).read_bytes(), (ROOT / module).read_bytes())
        for path in selected:
            self.assertTrue((self.stage / path).is_file())
        cwd.write_bytes(b"\0asm\1\0\0\0")
        with self.assertRaisesRegex(SystemExit, "canonical executable"):
            apply(self.stage, PACKAGE["RESOURCE_ROOT"], *args[2:])
        apply(*args)
        self.assertFalse(cwd.parent.exists())
        self.assertEqual(self.module.read_bytes(), UNSELECTED)
        final = {row["path"]: row for row in json.loads(self.runtime.read_text())["files"]}
        self.assertEqual(final[module]["sha256"], hashlib.sha256(selected[module]).hexdigest())
        batch = PACKAGE["SEARCH_BATCH_HOST"]
        for relative in (semantic, batch):
            original = (ROOT / relative).read_bytes()
            payload = (self.stage / relative).read_bytes()
            self.assertEqual(payload, selected[relative])
            self.assertLess(len(payload), len(original))
            self.assertEqual(final[relative], {"path": relative, "bytes": len(payload),
                                              "sha256": hashlib.sha256(payload).hexdigest(), "executable": False})
        stock = (ROOT / semantic).read_bytes()
        changed = (self.stage / semantic).read_bytes()
        self.assertEqual(stock.split(b"function createSemanticSearchDeadline", 1)[1],
                         changed.split(b"function createSemanticSearchDeadline", 1)[1])
        self.assertNotIn(b"batchTools", changed)
        self.assertIn(b"runSemanticSearch(workspace, config, args, { ...context, signal: deadline.signal })", changed)
        stock = (ROOT / batch).read_bytes()
        changed = (self.stage / batch).read_bytes()
        kept = lambda data: data[data.index(b"function compactBatchResult("):data.index(b"function enforceBatchBudgets(")
                                    if b"function enforceBatchBudgets(" in data else data.index(b"function queryBatchAbortError(")]
        self.assertEqual(kept(stock), kept(changed))
        self.assertEqual(stock.split(b"function queryBatchAbortError(", 1)[1].split(b"export {", 1)[0],
                         changed.split(b"function queryBatchAbortError(", 1)[1].split(b"export {", 1)[0])
        for name in (b"resolveQueryTerms", b"resolveBatchLimit", b"splitBatchLimit", b"enforceBatchBudgets",
                     b"summarizeBatchResults", b"stripContext"):
            self.assertIn(name, stock)
            self.assertNotIn(name, changed)
        for path, data in selected.items():
            if data is None:
                self.assertNotIn(path, final)
                self.assertFalse(os.path.lexists(self.stage / path))
        verify = PACKAGE["verify_released_search_payload"]
        verify(self.stage)
        for relative in (semantic, batch):
            (self.stage / relative).write_bytes((ROOT / relative).read_bytes())
            with self.assertRaisesRegex(SystemExit, "Semantic Search host"):
                verify(self.stage)
            (self.stage / relative).write_bytes(selected[relative])
        original_receipt = self.runtime.read_bytes()
        edited = json.loads(original_receipt)
        next(row for row in edited["files"] if row["path"] == batch)["sha256"] = "0" * 64
        self.runtime.write_text(json.dumps(edited))
        with self.assertRaisesRegex(SystemExit, "Semantic Search host"):
            verify(self.stage)
        self.runtime.write_bytes(original_receipt)
        (self.stage / PACKAGE["SEARCH_BRIDGES"][0]).write_bytes(b"unexpected legacy text owner")
        with self.assertRaisesRegex(SystemExit, "text Search owner"):
            verify(self.stage)

    def test_normal_release_sbom_requires_canonical_read_without_retired_projection(self):
        self.apply()
        PACKAGE["apply_release_action_modules"](
            self.stage, self.resource_root, self.binary, self.owner_receipt,
            PACKAGE["released_deb_local_setup_modules"](),
        )
        PACKAGE["verify_released_local_setup_payload"](self.stage)
        _, _, _, build = self.system_git_probe_build_fixture()
        stage_git = PACKAGE["stage_released_system_git_version"]
        with mock.patch.dict(stage_git.__globals__, run=build):
            stage_git(self.stage, self.resource_root, self.binary, self.owner_receipt)
        sbom = runpy.run_path(str(ROOT / "scripts/native-linux-deb-sbom.py"))
        self.assertEqual(sbom["SERVICE"], self.resource_root)
        extracted = self.root / "extracted"
        resources = extracted / self.resource_root
        resources.parent.mkdir(parents=True)
        self.stage.rename(resources)
        runtime = resources / self.runtime.name
        receipt = json.loads(runtime.read_bytes())
        receipt.update(electronImports=[], node={"path": "node-runtime/node", "version": "26.8.2"},
                       nativeDependencies=[])

        def put(relative, data):
            target = resources / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            receipt["files"].append({"path": relative, "bytes": len(data),
                                     "sha256": hashlib.sha256(data).hexdigest(), "executable": False})

        put("node-runtime/node", b"test node")
        put("node_modules/node-pty/package.json", b'{"name":"node-pty","version":"1.0.0"}')
        put("package-lock.json", b'{"packages":{"node_modules/node-pty":{"version":"1.0.0"}}}')
        put("public/main.js", b"test renderer")
        put("public/dashboard-bundle-dependencies.json", json.dumps({
            "schemaVersion": 1, "outputs": {"main.js": hashlib.sha256(b"test renderer").hexdigest()},
            "components": [{"bom-ref": "pkg:npm/renderer@1.0.0", "name": "renderer"}],
        }).encode())
        for relative in sbom["RUST_ARTIFACTS"]:
            target = extracted / relative
            if target == resources / PROJECTION or target == resources / PACKAGE["SYSTEM_GIT_PROBE_BINARY"]:
                continue  # The release transform already handled these.
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(b"test rust artifact")
        runtime.write_text(json.dumps(receipt))
        generate = sbom["native_deb_sbom"]
        def graph(crate, *_):
            deps = [(crate, "1.0.0")]
            if crate == "relai-mcp":
                deps.append(("relai-search-ranking-wasm", "0.1.0"))
            return deps

        with mock.patch.dict(generate.__globals__, {"cargo_runtime_graph": graph}):
            def inspect():
                return generate(self.binary, extracted, "1.3.0", "test-only")
            names = {item["name"] for item in inspect()["components"]}
            canonical = "usr/libexec/rel-ai-mcp-launcher/relai-mcp"
            self.assertIn(canonical, names)
            for key in ("PUBLIC_CATALOG_WASM", "DASHBOARD_CATALOG_WASM"):
                artifact = self.resource_root + "/" + PACKAGE[key]
                self.assertIn(artifact, names)
                self.assertEqual(sbom["RUST_ARTIFACTS"][artifact], ("relai-public-tool-catalog", sbom["WASM_TARGET"], ()))
            selected_adapter = self.resource_root + "/" + PACKAGE["SYSTEM_GIT_VERSION_ADAPTER"]
            retired_adapter = self.resource_root + "/" + PACKAGE["ELECTRON_GIT_VERSION_BRIDGE"]
            self.assertIn(selected_adapter, names)
            self.assertNotIn(retired_adapter, names)
            put(PACKAGE["ELECTRON_GIT_VERSION_BRIDGE"], b"unwanted Electron probe")
            with self.assertRaisesRegex(ValueError, "retired Electron Git version bridge"):
                inspect()
            (extracted / retired_adapter).unlink()
            receipt["files"].pop()
            self.assertNotIn(self.resource_root + "/" + PROJECTION, names)
            self.assertNotIn("relai-read-selection-wasm", names)
            self.assertIn("relai-search-ranking-wasm", names)
            self.assertNotIn(self.resource_root + "/" + PACKAGE["SEARCH_RANKING"], names)
            with mock.patch.dict(generate.__globals__, {"cargo_runtime_graph": lambda crate, *_: [(crate, "1.0.0")]}):
                with self.assertRaisesRegex(ValueError, "ranking dependency"):
                    inspect()
            ranking = PACKAGE["SEARCH_RANKING"]
            put(ranking, b"retired ranking projection")
            with self.assertRaisesRegex(ValueError, "retired text Search"):
                inspect()
            runtime.write_text(json.dumps(receipt))
            (resources / ranking).unlink()
            (resources / ranking).parent.rmdir()
            with self.assertRaisesRegex(ValueError, "retired text Search"):
                inspect()
            receipt["files"].pop()
            runtime.write_text(json.dumps(receipt))
            self.assertNotIn("relai-review-replay-wasm", names)
            for path in (PACKAGE["REPLAY_PROJECTION"], PACKAGE["REPLAY_CHECKSUM"]):
                put(path, b"retired verifier")
                with self.assertRaisesRegex(ValueError, "retired Replay"):
                    inspect()
                runtime.write_text(json.dumps(receipt))
                (resources / path).unlink()
                if path == PACKAGE["REPLAY_PROJECTION"]:
                    (resources / path).parent.rmdir()
                with self.assertRaisesRegex(ValueError, "retired Replay"):
                    inspect()
                receipt["files"].pop()
                runtime.write_text(json.dumps(receipt))
            put(PROJECTION, b"unexpected projection")
            with self.assertRaisesRegex(ValueError, "retired Read"):
                inspect()
            runtime.write_text(json.dumps(receipt))
            (resources / PROJECTION).unlink()
            (resources / PROJECTION).parent.rmdir()
            with self.assertRaisesRegex(ValueError, "retired Read"):
                inspect()
            receipt["files"].pop()
            runtime.write_text(json.dumps(receipt))
            (extracted / canonical).unlink()
            with self.assertRaisesRegex(ValueError, "Missing shipped component: " + canonical):
                inspect()

    def test_default_does_not_infer_from_owner_files(self):
        before = self.runtime.read_bytes()
        self.apply(None)
        self.assertEqual(self.module.read_bytes(), UNSELECTED)
        self.assertEqual(self.runtime.read_bytes(), before)
        self.assertEqual((ROOT / MODULE).read_bytes(), UNSELECTED)
        for relative in REMOVED:
            self.assertTrue((self.stage / relative).is_file())
        for relative, original in self.original_effects.items():
            self.assertEqual((self.stage / relative).read_bytes(), original)

    def test_selected_changes_only_owners_and_their_receipt_entries(self):
        before = copy.deepcopy(self.receipt)
        self.apply()
        after = json.loads(self.runtime.read_bytes())
        self.assertEqual(self.module.read_bytes(), SELECTED)
        for relative in REMOVED:
            self.assertFalse(os.path.lexists(self.stage / relative))
        self.assertFalse(os.path.lexists((self.stage / PROJECTION).parent))
        before["files"] = [entry for entry in before["files"] if entry["path"] not in REMOVED]
        replacements = {MODULE: SELECTED, **PACKAGE["selected_read_effects"](), **PACKAGE["selected_exec_effects"]()}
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

    def test_release_archive_rejects_any_return_of_legacy_effects(self):
        verify = PACKAGE["verify_released_read_payload"]
        with self.assertRaises(SystemExit):
            verify(self.stage)
        self.apply()
        verify(self.stage)
        for name in (*REMOVED, "src/bridge/legacyRead.runtime.js", "src/budgetResolver.runtime.js"):
            file = self.stage / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(b"retired payload")
            with self.subTest(name=name), self.assertRaises(SystemExit):
                verify(self.stage)
            file.unlink()
            if name == PROJECTION:
                file.parent.rmdir()
        for name, body in {MODULE: UNSELECTED, **self.original_effects}.items():
            file = self.stage / name
            old = file.read_bytes()
            file.write_bytes(body)
            with self.subTest(name=name), self.assertRaises(SystemExit):
                verify(self.stage)
            file.write_bytes(old)
        verify(self.stage)

    def test_normal_package_role_selects_read_without_an_override(self):
        desktop = self.root / "desktop"
        desktop.write_bytes(b"not an executable")
        for options, selected in (([], None), (["--release"], "rust"), (["--release-input"], "rust")):
            stage = mock.Mock(return_value={})
            build = mock.Mock()
            command = [str(PACKAGER), *options, str(desktop), str(self.binary), str(self.root / "fixture.deb")]
            with self.subTest(options=options), mock.patch.object(sys, "argv", command), \
                    mock.patch.dict(os.environ, SOURCE_DATE_EPOCH="1700000000"), \
                    mock.patch.dict(PACKAGE["main"].__globals__, build_config_doctor=lambda _: desktop,
                                    write_release_desktop=lambda *args: desktop,
                                    stage_service_resources=stage, _build_package=build):
                PACKAGE["main"]()
            stage.assert_called_once()
            build.assert_called_once()
            self.assertEqual(stage.call_args.kwargs["package_role"],
                             "deb-release" if selected else "deb-candidate")
            self.assertEqual(stage.call_args.kwargs["canonical_binary"] is not None, selected == "rust")
            self.assertEqual(build.call_args.kwargs["contract"]["release"], selected == "rust")
            self.assertEqual(stage.call_args.kwargs["canonical_receipt"] is not None, selected == "rust")

    def test_legacy_removal_is_preflighted_before_any_change(self):
        originals = {name: (self.stage / name).read_bytes() for name in (*EFFECT_PATHS, *REMOVED, MODULE)}
        before = self.runtime.read_bytes()
        for name, data in originals.items():
            if name not in REMOVED:
                continue
            target = self.stage / name
            target.write_bytes(data + b"changed")
            with self.subTest(name=name), self.assertRaises(SystemExit):
                self.apply()
            target.write_bytes(data)
            self.assertEqual(self.runtime.read_bytes(), before)
            self.assertEqual({key: (self.stage / key).read_bytes() for key in originals}, originals)
        extra = (self.stage / PROJECTION).with_name("other.wasm")
        extra.write_bytes(originals[PROJECTION])
        with self.assertRaisesRegex(SystemExit, "only the generated Read projection"):
            self.apply()
        self.assertEqual(extra.read_bytes(), originals[PROJECTION])
        self.assertEqual(self.runtime.read_bytes(), before)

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

    def test_release_desktop_dispatcher_omits_electron_bridge_without_changing_preflight(self):
        relative = PACKAGE["DESKTOP_DISPATCH"]
        module = self.stage / relative
        stock = module.read_bytes()
        dispatch = PACKAGE["desktop_dispatch_release_module"]
        selected = dispatch()
        # The stock Clipboard cancellation changes must not change the selected
        # Debian dispatcher, including its existing Clipboard refusal.
        self.assertEqual(hashlib.sha256(selected).hexdigest(),
                         "815509988f9bae4ba51b563bdb8c6e187fea420f8c791ddebff80bcb0acd1c53")
        with mock.patch.object(Path, "read_bytes", return_value=stock + b"\n"):
            with self.assertRaisesRegex(SystemExit, "changed its verified stock inputs"):
                dispatch()
        for marker in (b"configureDesktopNativeBridge", b"nativeDesktopBridge", b"native.text",
                       b"normalizeClipboardText", b"assertDesktopClipboardSize"):
            self.assertIn(marker, stock)
            self.assertNotIn(marker, selected)
        self.assertIn(stock.split(b"function resolveDesktopPath(")[1].split(b"function normalizeClipboardText(")[0],
                      selected)
        for marker in (b"context.signal?.throwIfAborted?.();", b"assertComputerControlEnabled(config);",
                       b"'Structured desktop operations require the Rel.AI desktop launcher.'"):
            self.assertIn(marker, selected)
        for owner in (b"launchDesktopApplication", b"openDesktopUri", b"openDesktopPath", b"revealDesktopPath"):
            self.assertIn(owner + b"(workspace, config, args, context, null", selected)
        apply_modules = PACKAGE["apply_release_action_modules"]
        apply_modules(self.stage, self.resource_root, self.binary, self.owner_receipt, {relative: selected})
        verify = PACKAGE["verify_released_desktop_dispatcher"]
        self.assertEqual(verify(self.stage), hashlib.sha256(selected).hexdigest())
        module.write_bytes(stock)
        with self.assertRaisesRegex(SystemExit, "still has its Electron bridge"):
            verify(self.stage)

    def test_installed_gate_compares_exact_archive_before_selector_probe(self):
        self.seed_deb_build_identity()
        displays = self.seed_computer_displays()
        self.seed_replay()
        self.seed_http_probe()
        self.seed_history()
        self.seed_process_actions()
        selected_search, _, _ = self.seed_search()
        self.apply()
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                               {**PACKAGE["http_probe_release_modules"](),
                                                **PACKAGE["work_status_release_modules"](), **selected_search})
        PACKAGE["declare_installed_replay_owner"](self.stage, self.resource_root, self.binary, self.owner_receipt)
        PACKAGE["declare_installed_process_owners"](self.stage, self.resource_root, self.binary, self.owner_receipt)
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                               PACKAGE["computer_displays_release_modules"]())
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                               {**dict.fromkeys(PACKAGE["ELECTRON_DESKTOP_BRIDGES"]),
                                                **PACKAGE["desktop_core_release_modules"](),
                                                PACKAGE["DESKTOP_DISPATCH"]: PACKAGE["desktop_dispatch_release_module"](),
                                                PACKAGE["DESKTOP_PROJECT_HTTP_ACTIONS"]: PACKAGE["desktop_project_http_release_module"]()})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                               PACKAGE["desktop_open_uri_release_modules"]())
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                               PACKAGE["desktop_reveal_release_modules"]())
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                               PACKAGE["desktop_open_path_release_modules"]())
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                               PACKAGE["desktop_application_release_modules"]())
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                               PACKAGE["browser_driver_release_modules"]())
        selector = self.stage / "src/mcp/installedRustActions.ts"
        display_host = self.stage / "src/mcp/installedComputerDisplays.js"
        uri_modules = tuple(self.stage / PACKAGE[key] for key in ("OPEN_URI_OWNER", "OPEN_URI_HOST", "REVEAL_OWNER", "REVEAL_HOST", "OPEN_PATH_OWNER", "APPLICATION_OWNER"))
        self.binary.chmod(0o700)
        archive = self.root / "archive"
        dispatcher = self.stage / PACKAGE["DESKTOP_DISPATCH"]
        core = tuple(self.stage / PACKAGE[key] for key in ("ELECTRON_CORE_BARREL", "ELECTRON_CORE_METADATA"))
        tidy = tuple(self.stage / relative for relative in PACKAGE["DEB_CHANGES_CALLERS"])
        project_handlers = self.stage / PACKAGE["DESKTOP_PROJECT_HTTP_ACTIONS"]
        probe_modules = tuple(self.stage / PACKAGE[key] for key in ("HTTP_PROBE_MODULE", "WORK_STATUS_ADAPTER",
                                                                   "SEARCH_MODULE", "SEARCH_BATCH_HOST",
                                                                   "SEMANTIC_SEARCH_BRIDGE", "PROCESS_READ_HOST",
                                                                   "PROCESS_READ_MODULE"))
        uia_relative = PACKAGE["DEB_WINDOWS_UIA"]
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                               {uia_relative: PACKAGE["deb_windows_uia_module"]()})
        uia = self.stage / uia_relative
        browser_driver = tuple(self.stage / PACKAGE[key] for key in (
            "DEB_BROWSER_RUNTIME", "DEB_BROWSER_PROFILE", "DEB_PLAYWRIGHT_BROWSER_DRIVER"))
        for file in (selector, display_host, dispatcher, project_handlers, *core, *uri_modules, *tidy,
                     *probe_modules, *browser_driver, uia, self.stage / "src/runtimeBuildIdentity.js",
                     *(file for file, _ in displays.values()), self.module, self.runtime, self.binary, self.owner_receipt):
            copied = archive / file.relative_to("/")
            copied.parent.mkdir(parents=True, exist_ok=True)
            copied.write_bytes(file.read_bytes())
        owner = SMOKE["selected_deb_read_owner"]
        real_stat = Path.stat
        real_run = subprocess.run
        probe = mock.Mock(return_value=mock.Mock(stdout=b"true"))

        def fixture_selector_or_projection(argv, *args, **kwargs):
            if (list(argv[:4]) == [SMOKE["SERVICE_NODE"], "--no-warnings", "--input-type=module", "-e"]
                    and "isInstalledRustBinding('relai_read')" in argv[-1]):
                return probe(argv, *args, **kwargs)
            # The sealed HTTP projector check computes exact expected adapter
            # bytes using the real packager helper. Mock the selector only.
            return real_run(argv, *args, **kwargs)

        def fixture_package_stat(file, *args, **kwargs):
            # Unit-only package UID substitution; no host path, chown, binary
            # execution, service or installed-runtime claim is involved.
            info = list(real_stat(file, *args, **kwargs))
            info[4] = 0
            return os.stat_result(info)

        with mock.patch.dict(owner.__globals__, RELEASE_INPUT=True, SERVICE_ROOT=self.stage), \
                mock.patch.object(Path, "stat", fixture_package_stat), \
                mock.patch.object(subprocess, "run", side_effect=fixture_selector_or_projection):
            _, actual_sha = owner(self.root, archive)
            self.assertEqual(actual_sha, hashlib.sha256(self.binary.read_bytes()).hexdigest())
            self.assertEqual(probe.call_count, 1)
            probe.reset_mock()
            for file in (selector, self.module, self.runtime):
                copied = archive / file.relative_to("/")
                original = copied.read_bytes()
                copied.write_bytes(original + b"\n")
                with self.subTest(file=file.name):
                    with self.assertRaisesRegex(RuntimeError, "differs from the exact release archive"):
                        owner(self.root, archive)
                    probe.assert_not_called()
                copied.write_bytes(original)

            browser_profile = self.stage / PACKAGE["DEB_BROWSER_PROFILE"]
            for file in (browser_profile, archive / browser_profile.relative_to("/")):
                original = file.read_bytes()
                file.write_bytes((ROOT / PACKAGE["DEB_BROWSER_PROFILE"]).read_bytes())
                with self.assertRaisesRegex(SystemExit, "changed the selected Browser runtime"):
                    owner(self.root, archive)
                probe.assert_not_called()
                file.write_bytes(original)

            for file in (*core, project_handlers):
                archived = archive / file.relative_to("/")
                for candidate in (file, archived):
                    original = candidate.read_bytes()
                    candidate.write_bytes(original + b"\n")
                    with self.subTest(changed=str(candidate.relative_to(self.root))):
                        expected = "Electron desktop callbacks" if file == project_handlers else "Electron desktop registration"
                        with self.assertRaisesRegex(SystemExit, expected):
                            owner(self.root, archive)
                        probe.assert_not_called()
                    candidate.write_bytes(original)

            batch = self.stage / PACKAGE["SEARCH_BATCH_HOST"]
            for path in (batch, archive / batch.relative_to("/")):
                expected = path.read_bytes()
                path.write_bytes((ROOT / PACKAGE["SEARCH_BATCH_HOST"]).read_bytes())
                with self.subTest(restored=str(path.relative_to(self.root))):
                    with self.assertRaisesRegex(SystemExit, "Semantic Search host"):
                        owner(self.root, archive)
                    probe.assert_not_called()
                path.write_bytes(expected)

            relative = PACKAGE["PROCESS_READ_ADAPTER"]
            retired = self.stage / relative
            for path in (retired, archive / retired.relative_to("/")):
                path.write_bytes((ROOT / relative).read_bytes())
                with self.subTest(restored=str(path.relative_to(self.root))):
                    with self.assertRaisesRegex(SystemExit, "superseded Node Process Read owner"):
                        owner(self.root, archive)
                    probe.assert_not_called()
                path.unlink()

            relative = PACKAGE["REPLAY_FINITE_ADAPTER"]
            retired = self.stage / relative
            for path in (retired, archive / retired.relative_to("/")):
                path.write_bytes((ROOT / relative).read_bytes())
                with self.subTest(restored=str(path.relative_to(self.root))):
                    with self.assertRaisesRegex(SystemExit, "superseded finite Replay projector"):
                        owner(self.root, archive)
                    probe.assert_not_called()
                path.unlink()

            relative = PACKAGE["HTTP_PROBE_RETIRED"]
            retired = self.stage / relative
            for path in (retired, archive / retired.relative_to("/")):
                path.write_bytes((ROOT / relative).read_bytes())
                with self.subTest(restored=str(path.relative_to(self.root))):
                    with self.assertRaisesRegex(SystemExit, "superseded HTTP validation projector"):
                        owner(self.root, archive)
                    probe.assert_not_called()
                path.unlink()

            relative = PACKAGE["ELECTRON_IPC_CONTRACT"]
            contract = self.stage / relative
            for path in (contract, archive / contract.relative_to("/")):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes((ROOT / relative).read_bytes())
                with self.subTest(injected=str(path.relative_to(self.root))):
                    with self.assertRaisesRegex(SystemExit, "Electron desktop bridge or IPC contract"):
                        owner(self.root, archive)
                    probe.assert_not_called()
                path.unlink()

            # Matching receipts are insufficient when they both claim a
            # retired module that is absent from the filesystem.
            original = self.runtime.read_bytes()
            restored = json.loads(original)
            restored["files"].append(next(row for row in self.receipt["files"] if row["path"] == relative))
            archive_runtime = archive / self.runtime.relative_to("/")
            try:
                for path in (self.runtime, archive_runtime):
                    path.write_text(json.dumps(restored))
                with self.assertRaisesRegex(SystemExit, "Electron desktop bridge or IPC contract"):
                    owner(self.root, archive)
                probe.assert_not_called()
            finally:
                for path in (self.runtime, archive_runtime):
                    path.write_bytes(original)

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
            if relative in EFFECT_PATHS:
                self.assertNotIn(b"import ", changed)
            else:
                self.assertNotRegex(changed, rb"\b(?:runIsolatedCommand|isolatedDockerArguments|projectReadOnlyExecReceipt|existingTrackedExecReceipt)\b")
                if relative == EXEC_PATHS[0]:
                    self.assertEqual(changed, b"export { executeCommand, projectReceipt } from '../mcp/installedExec.js';\n")
            self.assertEqual((ROOT / relative).read_bytes(), original)
        self.assertEqual(hashlib.sha256((self.stage / EFFECT_PATHS[1]).read_bytes()).hexdigest(),
                         "ef4bb96ea53b52df08e086e90745c724ef2beace94a865a13aadb6abbab2519f")

    def test_selected_deb_refuses_a_second_compiled_legacy_body(self):
        before = self.module.read_bytes(), self.runtime.read_bytes()
        for name in ("src/bridge/legacyRead.runtime.js", "src/budgetResolver.runtime.js"):
            file = self.stage / name
            file.write_bytes(b"unwanted compiled body")
            with self.subTest(name=name), self.assertRaisesRegex(SystemExit, "second compiled legacy Read body"):
                self.apply()
            self.assertEqual((self.module.read_bytes(), self.runtime.read_bytes()), before)
            file.unlink()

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

    def seed_snapshot(self):
        for relative in ("src/mcp/installedSnapshotOwnership.js", "src/bridge/snapshot.js",
                         "src/bridge/snapshotManifests.js"):
            data = (ROOT / relative).read_bytes()
            (self.stage / relative).write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

    def seed_git_dependency_projection(self):
        manifest = json.loads((ROOT / "package.json").read_bytes())
        del manifest["dependencies"]["simple-git"]
        manifest["bundleDependencies"].remove("simple-git")
        for relative, data in (
            ("package.json", json.dumps(manifest).encode("utf-8")),
            ("package-lock.json", (ROOT / "package-lock.json").read_bytes()),
            ("node_modules/debug/package.json", b"{}"),
        ):
            target = self.stage / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()
        return manifest

    def seed_git_admission_owner(self):
        owner = PACKAGE["GIT_ADMISSION_MODULE"]
        legacy = PACKAGE["GIT_ADMISSION_LEGACY"]
        for relative in (owner, legacy):
            payload = (ROOT / relative).read_bytes()
            target = self.stage / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(payload)
            self.receipt["files"].append({"path": relative, "bytes": len(payload),
                "sha256": hashlib.sha256(payload).hexdigest(), "executable": False})
        self.write_runtime()

    def test_selected_git_admission_dependency_inventory_is_fail_closed(self):
        verify = PACKAGE["verify_released_git_admission_payload"]
        for action in ("draft_pr", "push", "commit", "edit"):
            for relative, data in PACKAGE[f"{action}_release_modules"]().items():
                target = self.stage / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
        manifest = self.seed_git_dependency_projection()
        self.seed_git_admission_owner()
        selected = self.stage / PACKAGE["GIT_ADMISSION_MODULE"]
        stock = selected.read_bytes()
        with self.assertRaisesRegex(SystemExit, "stock Git repository admission"):
            verify(self.stage)
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                                PACKAGE["git_admission_release_modules"]())
        verify(self.stage)
        self.receipt = json.loads((self.stage / "relai-service-runtime.json").read_bytes())
        self.assertNotIn(b"gitClient", selected.read_bytes())
        for relative in PACKAGE["GIT_ADMISSION_FORBIDDEN"]:
            retired = self.stage / relative
            self.assertFalse(os.path.lexists(retired))
            retired.symlink_to("missing-retired-fixture")
            with self.assertRaisesRegex(SystemExit, "stock Git repository admission"):
                verify(self.stage)
            retired.unlink()
            self.receipt["files"].append({"path": relative})
            self.write_runtime()
            with self.assertRaisesRegex(SystemExit, "stock Git repository admission"):
                verify(self.stage)
            self.receipt["files"].pop()
            self.write_runtime()
        selected.write_bytes(stock)
        with self.assertRaisesRegex(SystemExit, "stock Git repository admission"):
            verify(self.stage)
        selected.write_bytes(PACKAGE["DEB_GIT_ADMISSION"])

        edit = self.stage / "src/bridge/editOwner.js"
        original = edit.read_bytes()
        edit.write_bytes(b"stock edit")
        with self.assertRaisesRegex(SystemExit, "installed Edit owner"):
            verify(self.stage)
        edit.write_bytes(original)

        package = self.stage / "node_modules/simple-git"
        package.mkdir()
        with self.assertRaisesRegex(SystemExit, "dependency inventory"):
            verify(self.stage)
        package.rmdir()
        self.receipt["files"].append({"path": "node_modules/other/node_modules/@simple-git/argv-parser/package.json"})
        self.write_runtime()
        with self.assertRaisesRegex(SystemExit, "dependency inventory"):
            verify(self.stage)
        self.receipt["files"].pop()
        self.write_runtime()

        manifest["dependencies"]["simple-git"] = "^4.0.2"
        (self.stage / "package.json").write_text(json.dumps(manifest))
        with self.assertRaisesRegex(SystemExit, "retired manifest"):
            verify(self.stage)

    def test_snapshot_has_no_read_dependency_and_no_legacy_body_in_sealed_release(self):
        self.seed_snapshot()
        select = PACKAGE["declare_installed_snapshot_owner"]
        verify = PACKAGE["verify_released_snapshot_payload"]
        manifest = self.stage / "src/bridge/snapshotManifests.js"
        main = self.stage / "src/bridge/snapshot.js"
        marker = self.stage / "src/mcp/installedSnapshotOwnership.js"
        old = main.read_bytes()
        manifest.write_bytes(b"unsealed")
        with self.assertRaises(SystemExit):
            select(self.stage, self.resource_root, self.binary, self.owner_receipt)
        self.assertEqual(main.read_bytes(), old)
        manifest.write_bytes((ROOT / "src/bridge/snapshotManifests.js").read_bytes())
        select(self.stage, self.resource_root, self.binary, self.owner_receipt)
        self.assertEqual(marker.read_bytes(), b"export const INSTALLED_SNAPSHOT_OWNER = 'linux-x64-deb-rust';\n")
        self.assertEqual(self.module.read_bytes(), UNSELECTED)
        self.assertFalse(manifest.exists())
        self.assertNotIn(b"readSnapshotManifests", main.read_bytes())
        self.assertIn(b"LEGACY_SNAPSHOT_OWNER_REMOVED", main.read_bytes())
        verify(self.stage)
        entries = {entry["path"]: entry for entry in json.loads(self.runtime.read_bytes())["files"]}
        self.assertNotIn("src/bridge/snapshotManifests.js", entries)
        for file in (main, marker):
            entry = entries[file.relative_to(self.stage).as_posix()]
            self.assertEqual((entry["bytes"], entry["sha256"]), (file.stat().st_size, hashlib.sha256(file.read_bytes()).hexdigest()))
        main.write_bytes(old)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def seed_diagnostics(self):
        relative = PACKAGE["DIAGNOSTICS_MODULE"]
        data = (ROOT / relative).read_bytes()
        (self.stage / relative).write_bytes(data)
        self.receipt["files"].append({"path": relative, "bytes": len(data),
            "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

    def test_diagnostics_removes_unselected_owner_and_rejects_restore(self):
        self.seed_diagnostics()
        relative = PACKAGE["DIAGNOSTICS_MODULE"]
        file = self.stage / relative
        before = file.read_bytes()
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                                 {relative: PACKAGE["DEB_DIAGNOSTICS"]})
        PACKAGE["verify_released_diagnostics_payload"](self.stage)
        self.assertEqual(file.read_bytes(), b"export { relaiDiagnosticsRun } from '../mcp/installedDiagnostics.js';\n")
        file.write_bytes(before)
        with self.assertRaises(SystemExit):
            PACKAGE["verify_released_diagnostics_payload"](self.stage)

    def seed_checks(self):
        relative = PACKAGE["CHECKS_MODULE"]
        data = (ROOT / relative).read_bytes()
        (self.stage / relative).write_bytes(data)
        self.receipt["files"].append({"path": relative, "bytes": len(data),
            "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

    def test_checks_removes_unselected_owner_and_rejects_restore(self):
        self.seed_checks()
        relative = PACKAGE["CHECKS_MODULE"]
        file = self.stage / relative
        before = file.read_bytes()
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt,
                                                 {relative: PACKAGE["DEB_CHECKS"]})
        PACKAGE["verify_released_checks_payload"](self.stage)
        self.assertEqual(file.read_bytes(), b"export { relaiVerify } from '../mcp/installedChecks.js';\nexport { hasRequestedChecks } from './validationChecks.js';\n")
        file.write_bytes(before)
        with self.assertRaises(SystemExit):
            PACKAGE["verify_released_checks_payload"](self.stage)

    def seed_http_probe(self):
        for relative in PACKAGE["http_probe_release_modules"]():
            data = (ROOT / relative).read_bytes()
            (self.stage / relative).write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

    def test_http_probe_requires_the_action_and_removes_the_bounded_legacy_projector(self):
        self.seed_http_probe()
        self.seed_history()
        modules = PACKAGE["http_probe_release_modules"]()
        owner, retired, adapter = (PACKAGE[key] for key in ("HTTP_PROBE_MODULE", "HTTP_PROBE_RETIRED",
                                                          "WORK_STATUS_ADAPTER"))
        self.assertEqual(set(modules), {owner, retired})
        retired_bytes = (ROOT / retired).read_bytes()
        original_adapter = (ROOT / adapter).read_bytes()
        self.assertIn(b"bindHealthProjection", retired_bytes)
        self.assertIn(b"nativeHttpHealthAvailable", original_adapter)
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_http_probe_payload"]
        apply(self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        with self.assertRaisesRegex(SystemExit, "sealed canonical action"):
            verify(self.stage)  # unselected shared adapter alone must not pass
        apply(self.stage, self.resource_root, self.binary, self.owner_receipt, PACKAGE["work_status_release_modules"]())
        verify(self.stage)
        self.assertEqual((self.stage / owner).read_bytes(),
                         b"export { relaiHttpProbe } from '../mcp/installedHttpProbe.js';\n")
        self.assertFalse(os.path.lexists(self.stage / retired))
        selected = (self.stage / adapter).read_bytes()
        self.assertNotRegex(selected, rb"legacyHttpHealth|bindHealthProjection|projectNativeHttpHealth|nativeHttpHealthAvailable")
        for survivor in (b"nativeReplayAvailable", b"listLegacyProcesses", b"withPinnedRetainedSource"):
            self.assertIn(survivor, selected)
        for name, expected in ((owner, modules[owner]), (adapter, selected)):
            (self.stage / name).write_bytes((ROOT / name).read_bytes())
            with self.assertRaisesRegex(SystemExit, "sealed canonical action"):
                verify(self.stage)
            (self.stage / name).write_bytes(expected)
        (self.stage / retired).write_bytes(retired_bytes)
        with self.assertRaisesRegex(SystemExit, "superseded HTTP validation projector"):
            verify(self.stage)
        (self.stage / retired).unlink()
        sealed = self.runtime.read_bytes()
        altered = json.loads(sealed)
        altered["files"].append(next(row for row in self.receipt["files"] if row["path"] == retired))
        self.runtime.write_text(json.dumps(altered))
        with self.assertRaisesRegex(SystemExit, "superseded HTTP validation projector"):
            verify(self.stage)
        self.runtime.write_bytes(sealed)
        verify(self.stage)

    def seed_draft_pr(self):
        seeded = {}
        for relative in ("src/repo/publicDraftPr.js", "src/repo/draftDiffOwner.js"):
            data = (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
            seeded[relative] = (file, data)
        self.write_runtime()
        return seeded

    def seed_push(self):
        seeded = {}
        for relative in ("src/repo/publicPush.js", "src/repo/pushEffectOwner.js"):
            original = (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(original)
            self.receipt["files"].append({"path": relative, "bytes": len(original),
                "sha256": hashlib.sha256(original).hexdigest(), "executable": False})
            seeded[relative] = (file, original)
        self.write_runtime()
        return seeded

    def test_push_replaces_only_registration_and_effect_owner(self):
        seeded = self.seed_push()
        modules = PACKAGE["push_release_modules"]()
        self.assertEqual(modules, {
            "src/repo/publicPush.js": b"export { pushBranch } from '../mcp/installedPush.js';\n",
            "src/repo/pushEffectOwner.js":
                b"export { executePushCommand as runPushEffect, executePushRemoteNames as readPushRemoteNames, executePushRemoteUrls as readPushRemoteUrls, executePushReference as readPushReference } from '../mcp/installedExec.js';\n",
        })
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_push_payload"]
        verify(self.stage)
        for relative, (file, original) in seeded.items():
            with self.subTest(relative=relative):
                self.assertEqual(file.read_bytes(), modules[relative])
                file.write_bytes(original)
                try:
                    with self.assertRaises(SystemExit):
                        verify(self.stage)
                finally:
                    file.write_bytes(modules[relative])

    def test_draft_pr_replaces_only_registration_and_local_diff_owner(self):
        seeded = self.seed_draft_pr()
        modules = PACKAGE["draft_pr_release_modules"]()
        self.assertEqual(modules, {
            "src/repo/publicDraftPr.js": b"export { draftPr } from '../mcp/installedDraftPr.js';\n",
            "src/repo/draftDiffOwner.js":
                b"export { executeDraftDiffUnit as runDraftDiffObservation, executeDraftRefUnit as runDraftRefObservation } from '../mcp/installedExec.js';\n",
        })
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_draft_pr_payload"]
        verify(self.stage)
        for relative, (file, original) in seeded.items():
            with self.subTest(relative=relative):
                self.assertEqual(file.read_bytes(), modules[relative])
                file.write_bytes(original)
                try:
                    with self.assertRaises(SystemExit):
                        verify(self.stage)
                finally:
                    file.write_bytes(modules[relative])

    def seed_commit(self):
        seeded = {}
        for relative in ("src/repo/publicCommit.js", "src/repo/commitCommandOwner.js"):
            data = (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
            seeded[relative] = file, data
        self.write_runtime()
        return seeded

    def test_commit_replaces_the_public_registration_and_stock_transaction_commands(self):
        stock = self.seed_commit()
        registration, owner = "src/repo/publicCommit.js", "src/repo/commitCommandOwner.js"
        modules = PACKAGE["commit_release_modules"]()
        self.assertEqual(set(modules), {registration, owner})
        self.assertEqual(modules[registration], b"export { commit } from '../mcp/installedCommit.js';\n")
        stock_commands = stock[owner][1]
        for command in (b"['rev-parse', '--git-path', 'index']", b"['add','-A']",
                        b"['diff','--cached','--name-only','-z'",
                        b"['commit'", b"['reset','--quiet','HEAD','--'"):
            self.assertIn(command, stock_commands)
            self.assertNotIn(command, modules[owner])
        self.assertIn(b"LEGACY_COMMIT_COMMAND_REMOVED", modules[owner])
        self.assertIn(b"executed:false", modules[owner])
        self.assertNotIn(b"runProcess(", modules[owner])
        self.assertNotIn(b"runReadOnlyProcess(", modules[owner])
        self.assertIn(b"retired as readLegacyCommitIndexLocation", modules[owner])
        transaction = (ROOT / "src/repo/gitIndexTransaction.ts").read_bytes()
        self.assertNotIn(b"--git-path", transaction)
        self.assertIn(b"options.readLocation(timeout)", transaction)
        self.assertIn(b"readLegacyCommitIndexLocation(cwd, config, timeout, options.signal)", transaction)
        selected = (ROOT / "src/mcp/installedCommit.js").read_bytes()
        self.assertIn(b"readLocation:timeout => runFixed('index-location'", selected)
        self.assertNotIn(b"runProcess(", selected)
        self.assertNotIn(b"runReadOnlyProcess(", selected)
        self.assertIn(b"executeCommitCommand", selected)
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_commit_payload"]
        verify(self.stage)
        inventory = json.loads((self.stage / "relai-service-runtime.json").read_bytes())["files"]
        for relative, (file, original) in stock.items():
            with self.subTest(relative=relative):
                body = modules[relative]
                self.assertEqual(file.read_bytes(), body)
                self.assertIn({"path": relative, "bytes": len(body),
                               "sha256": hashlib.sha256(body).hexdigest(), "executable": False}, inventory)
                file.write_bytes(original)
                try:
                    with self.assertRaises(SystemExit):
                        verify(self.stage)
                finally:
                    file.write_bytes(body)

    def seed_restore(self):
        relative = "src/bridge/restore.js"
        data = (ROOT / relative).read_bytes()
        file = self.stage / relative
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(data)
        self.receipt["files"].append({"path": relative, "bytes": len(data),
            "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()
        return relative, file, data

    def test_restore_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_restore()
        modules = PACKAGE["restore_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_restore_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { relaiRestorePaths } from '../mcp/installedRestore.js';\n")
        self.assertNotIn(b"normalizePaths", file.read_bytes())
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def seed_edit(self):
        stock = {}
        for relative in ("src/bridge/editOwner.js", PACKAGE["UNIFIED_PATCH_OWNER"]):
            data = (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
            stock[relative] = data
        self.write_runtime()
        return stock

    def test_edit_replaces_public_registration_and_stock_unified_git_bodies(self):
        stock = self.seed_edit()
        modules = PACKAGE["edit_release_modules"]()
        self.assertEqual(set(modules), set(stock))
        shim = self.stage / PACKAGE["UNIFIED_PATCH_OWNER"]
        self.assertIn(b'["apply", "--check",', shim.read_bytes())
        self.assertIn(b'["apply", "-"]', shim.read_bytes())
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_edit_payload"]
        verify(self.stage)
        self.assertEqual((self.stage / "src/bridge/editOwner.js").read_bytes(),
                         b"export { executeEdit } from '../mcp/installedEdit.js';\n")
        self.assertNotIn(b"runProcess", shim.read_bytes())
        self.assertNotIn(b"runReadOnlyProcess", shim.read_bytes())
        inventory = json.loads((self.stage / "relai-service-runtime.json").read_bytes())["files"]
        for relative, data in stock.items():
            selected = modules[relative]
            self.assertIn({"path": relative, "bytes": len(selected),
                "sha256": hashlib.sha256(selected).hexdigest(), "executable": False}, inventory)
            self.assertEqual((ROOT / relative).read_bytes(), data)
            file = self.stage / relative
            file.write_bytes(data)
            with self.assertRaisesRegex(SystemExit, "installed Edit owner"):
                verify(self.stage)
            file.write_bytes(selected)
        verify(self.stage)

    def seed_automation_status(self, resource, module="statusOwner.js"):
        relative = f"src/{resource}/{module}"
        data = (ROOT / relative).read_bytes()
        file = self.stage / relative
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(data)
        self.receipt["files"].append({"path": relative, "bytes": len(data),
            "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()
        return relative, file, data

    def test_ui_stop_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_automation_status("computer", "uiStopOwner.js")
        modules = PACKAGE["ui_stop_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_ui_stop_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { uiConsole, uiInteract, uiNavigate, uiNetwork, uiReload, uiScreenshot, uiSnapshot, uiStart, uiStop, uiViewport } from '../mcp/installedUiStop.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_start_replaces_only_its_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "startOwner.js")
        modules = PACKAGE["browser_start_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_start_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserStart } from '../mcp/installedBrowserStart.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_debian_browser_uses_only_local_driver_and_preserves_private_profiles(self):
        modules = PACKAGE["browser_driver_release_modules"]()
        removed = PACKAGE["DEB_ELECTRON_BROWSER_FILES"]
        runtime = PACKAGE["DEB_BROWSER_RUNTIME"]
        profile = PACKAGE["DEB_BROWSER_PROFILE"]
        driver = PACKAGE["DEB_PLAYWRIGHT_BROWSER_DRIVER"]
        stock = (ROOT / runtime).read_bytes()
        stock_profile = (ROOT / profile).read_bytes()
        self.assertEqual(set(modules), {*removed, runtime, profile})
        self.assertEqual(modules[runtime], re.sub(
            rb"(?m)^      await clearBrowserProfileSession\(directory\);\n", b"",
            stock.replace(b"clearBrowserProfileSession, launchBrowserDriver",
                          b"launchLocalBrowserDriver as launchBrowserDriver").replace(
                              b"from './browserDriver.ts';", b"from './playwrightBrowserDriver.ts';")))
        for marker in (b"pendingProfiles.add(profileKey);", b"assertPersistentBrowserProfileSafe",
                       b"await clearPersistentBrowserProfile(config, browserProfilePrincipalFingerprint(context.principal))"):
            self.assertIn(marker, modules[runtime])
        apply = PACKAGE["apply_release_action_modules"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        with self.assertRaisesRegex(SystemExit, "exact Electron Browser bridge"):
            apply(*args, {**modules, runtime: stock})
        with self.assertRaisesRegex(SystemExit, "exact Electron Browser bridge"):
            apply(*args, {**modules, profile: stock_profile})
        apply(*args, modules)
        verify = PACKAGE["verify_released_browser_driver_payload"]
        verify(self.stage)
        sealed = self.runtime.read_bytes()
        for relative in PACKAGE["DEB_ELECTRON_BROWSER_FORBIDDEN"]:
            self.assertIsNone(modules.get(relative))
            file = self.stage / relative
            self.assertFalse(os.path.lexists(file))
            self.assertFalse(any(row["path"] == relative for row in json.loads(sealed)["files"]))
            file.write_bytes(b"unused Electron resource fixture")
            with self.assertRaisesRegex(SystemExit, "retained an Electron Browser bridge resource"):
                verify(self.stage)
            file.unlink()
            inventory = json.loads(sealed)
            inventory["files"].append({"path": relative})
            self.runtime.write_text(json.dumps(inventory))
            with self.assertRaisesRegex(SystemExit, "retained an Electron Browser bridge resource"):
                verify(self.stage)
            self.runtime.write_bytes(sealed)
        self.assertEqual((self.stage / driver).read_bytes(), (ROOT / driver).read_bytes())
        (self.stage / runtime).write_bytes(stock)
        with self.assertRaisesRegex(SystemExit, "changed the selected Browser runtime"):
            verify(self.stage)
        (self.stage / runtime).write_bytes(modules[runtime])
        (self.stage / profile).write_bytes(stock_profile)
        with self.assertRaisesRegex(SystemExit, "changed the selected Browser runtime"):
            verify(self.stage)
        (self.stage / profile).write_bytes(modules[profile])
        verify(self.stage)

        # Execute the existing local-IO and private profile tests against the
        # exact staged runtime and profile module, without either Electron bridge.
        program = r"""
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {registerHooks} from 'node:module';
import {pathToFileURL} from 'node:url';
const [stagedRuntime, sourceRuntime, stagedProfile, sourceProfile, test] =
  process.argv.slice(1).map(x => String(pathToFileURL(x)));
const selected = new Map([
  [sourceRuntime, fs.readFileSync(new URL(stagedRuntime))],
  [sourceProfile, fs.readFileSync(new URL(stagedProfile))]
]);
const loads = [];
registerHooks({
  resolve(specifier, context, next) {
    const result = next(specifier, context);
    assert.doesNotMatch(result.url, /\/browser\/(browserDriver|nativeBridge)\.ts(?:$|[?#])/);
    return result;
  },
  load(url, context, next) {
    if (!selected.has(url)) return next(url, context);
    loads.push(url);
    return {format:'module-typescript', source:selected.get(url), shortCircuit:true};
  },
});
process.argv.push('--debian-without-electron-profile-controls');
await import(test);
assert.deepEqual(loads.sort(), [...selected.keys()].sort());
"""
        completed = subprocess.run(["node", "--input-type=module", "-e", program, str(self.stage / runtime),
                                    str((ROOT / runtime).resolve(strict=True)), str(self.stage / profile),
                                    str((ROOT / profile).resolve(strict=True)),
                                    str((ROOT / "test/browser-local-io-unit.mjs").resolve(strict=True))],
                                   capture_output=True, text=True, check=False, timeout=15)
        self.assertEqual(completed.returncode, 0, completed.stderr)

    def test_browser_download_replaces_only_its_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "downloadOwner.js")
        modules = PACKAGE["browser_download_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_download_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserDownload } from '../mcp/installedBrowserDownload.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_screenshot_replaces_only_its_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "screenshotOwner.js")
        modules = PACKAGE["browser_screenshot_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_screenshot_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserScreenshot } from '../mcp/installedBrowserScreenshot.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_desktop_reveal_retires_only_its_debian_legacy_owner(self):
        owner, retired, host = [PACKAGE[key] for key in ("REVEAL_OWNER", "REVEAL_RETIRED", "REVEAL_HOST")]
        declaration = PACKAGE["desktop_reveal_release_modules"]()
        verify = PACKAGE["verify_released_desktop_reveal_payload"]
        self.assertEqual(declaration, {
            owner: b"export { revealDesktopPath } from '../mcp/installedDesktopReveal.js';\n", retired: None})
        self.assertIsNotNone(compile(SMOKE["REVEAL_RECORDER"], "reveal-capture", "exec"))
        self.check_desktop_payload(owner, retired, host, declaration, verify)

    def test_desktop_open_path_retires_only_its_debian_legacy_owner(self):
        owner, retired, host = [PACKAGE[key] for key in ("OPEN_PATH_OWNER", "OPEN_PATH_RETIRED", "OPEN_PATH_HOST")]
        declaration = PACKAGE["desktop_open_path_release_modules"]()
        verify = PACKAGE["verify_released_desktop_open_path_payload"]
        self.check_desktop_payload(owner, retired, host, declaration, verify)

    def test_desktop_application_retires_only_its_debian_legacy_owner(self):
        owner, retired, host = [PACKAGE[key] for key in ("APPLICATION_OWNER", "APPLICATION_RETIRED", "APPLICATION_HOST")]
        declaration = PACKAGE["desktop_application_release_modules"]()
        verify = PACKAGE["verify_released_desktop_application_payload"]
        self.assertEqual(declaration, {
            owner: b"export { launchDesktopApplication } from '../mcp/installedDesktopOpenUri.js';\n", retired: None})
        self.check_desktop_payload(owner, retired, host, declaration, verify)

    def test_desktop_open_uri_retires_only_its_debian_legacy_owner(self):
        owner, retired, host = [PACKAGE[key] for key in ("OPEN_URI_OWNER", "OPEN_URI_RETIRED", "OPEN_URI_HOST")]
        declaration = PACKAGE["desktop_open_uri_release_modules"]()
        verify = PACKAGE["verify_released_desktop_open_uri_payload"]
        self.check_desktop_payload(owner, retired, host, declaration, verify)

    def check_desktop_payload(self, owner, retired, host, declaration, verify):
        apply = PACKAGE["apply_release_action_modules"]
        self.assertEqual(PACKAGE["desktop_role_dependencies"]({"release": True}), {"xdg-utils", "libgtk-3-bin"})
        self.assertEqual(PACKAGE["desktop_role_dependencies"]({"release": False}), set())
        self.assertEqual(set(declaration), {owner, retired})
        self.assertIsNone(declaration[retired])
        before = {path: (self.stage / path).read_bytes() for path in (owner, retired, host, "unrelated.txt")}
        with self.assertRaises(SystemExit):
            verify(self.stage)
        self.apply()
        with self.assertRaises(SystemExit):
            apply(self.stage, "generic", self.binary, self.owner_receipt, declaration)
        self.assertEqual({path: (self.stage / path).read_bytes() for path in before}, before)
        apply(self.stage, self.resource_root, self.binary, self.owner_receipt, declaration)
        verify(self.stage)
        self.assertEqual((self.stage / owner).read_bytes(), declaration[owner])
        self.assertFalse(os.path.lexists(self.stage / retired))
        self.assertEqual((self.stage / host).read_bytes(), before[host])
        self.assertEqual((self.stage / "unrelated.txt").read_bytes(), before["unrelated.txt"])
        (self.stage / retired).write_bytes(before[retired])
        with self.assertRaises(SystemExit):
            verify(self.stage)
        (self.stage / retired).unlink()
        (self.stage / host).write_bytes(before[host] + b"// wrong bytes")
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_interact_replaces_only_its_public_registration(self):
        relative, file, original = self.seed_automation_status("browser", "interactOwner.js")
        modules = PACKAGE["browser_interact_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_interact_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserInteract } from '../mcp/installedBrowserInteract.js';\n")
        file.write_bytes(original)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_status_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_automation_status("browser")
        modules = PACKAGE["browser_status_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_status_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserStatus } from '../mcp/installedBrowserStatus.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_snapshot_replaces_only_its_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "snapshotOwner.js")
        modules = PACKAGE["browser_snapshot_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_snapshot_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserSnapshot } from '../mcp/installedBrowserSnapshot.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_stop_replaces_only_its_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "stopOwner.js")
        modules = PACKAGE["browser_stop_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_stop_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserStop } from '../mcp/installedBrowserStop.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_tabs_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "tabsOwner.js")
        modules = PACKAGE["browser_tabs_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_tabs_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserTabs } from '../mcp/installedBrowserTabs.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_close_tab_replaces_only_its_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "closeTabOwner.js")
        modules = PACKAGE["browser_close_tab_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_close_tab_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserCloseTab } from '../mcp/installedBrowserCloseTab.js';\n")
    def test_browser_handoff_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "handoffOwner.js")
        modules = PACKAGE["browser_handoff_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_handoff_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserHandoff } from '../mcp/installedBrowserHandoff.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_navigate_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "navigateOwner.js")
        modules = PACKAGE["browser_navigate_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_navigate_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserNavigate } from '../mcp/installedBrowserNavigate.js';\n")
    def test_browser_resume_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "resumeOwner.js")
        modules = PACKAGE["browser_resume_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_resume_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserResume } from '../mcp/installedBrowserResume.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_upload_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "uploadOwner.js")
        modules = PACKAGE["browser_upload_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_upload_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserUpload } from '../mcp/installedBrowserUpload.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_browser_open_tab_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_automation_status("browser", "openTabOwner.js")
        modules = PACKAGE["browser_open_tab_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_browser_open_tab_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { browserOpenTab } from '../mcp/installedBrowserOpenTab.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_computer_status_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_automation_status("computer")
        modules = PACKAGE["computer_status_release_modules"]()
        self.assertEqual(set(modules), {relative})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_computer_status_payload"]
        verify(self.stage)
        self.assertEqual(file.read_bytes(), b"export { computerStatus, computerStop, computerApp } from '../mcp/installedComputerStatus.js';\nexport async function renderComputerStatus() { throw new Error('LEGACY_COMPUTER_STATUS_OWNER_REMOVED'); }\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def seed_compose(self):
        relative = "src/tools/composition.js"
        file = self.stage / relative
        file.parent.mkdir(parents=True, exist_ok=True)
        data = (ROOT / relative).read_bytes()
        file.write_bytes(data)
        self.receipt["files"].append({"path": relative, "bytes": len(data),
            "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()
        return relative, file, data

    def seed_deb_build_identity(self):
        identity = "src/runtimeBuildIdentity.js"
        for relative in (identity, "src/buildProvenance.js"):
            (self.stage / relative).write_bytes((ROOT / relative).read_bytes())
        subprocess.run(["node", "--input-type=module", "--eval",
                        "import {retireNativeNodeBuildProvenance} from './scripts/node-runtime-utils.mjs';"
                        "await retireNativeNodeBuildProvenance(process.argv[1],process.argv[2]);",
                        self.stage, ROOT], check=True, cwd=ROOT, timeout=10)
        data = (self.stage / identity).read_bytes()
        self.receipt["files"].append({"path": identity, "bytes": len(data),
                                      "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

    def test_release_build_identity_refuses_stale_artifacts_and_resealed_reader(self):
        self.seed_deb_build_identity()
        verify = PACKAGE["verify_released_build_identity"]
        verify(self.stage)
        for relative in ("src/buildProvenance.js", "build-provenance.json"):
            stale = self.stage / relative
            stale.write_bytes(b"{}")
            with self.assertRaises(SystemExit):
                verify(self.stage)
            stale.unlink()
            self.receipt["files"].append({"path": relative})
            self.write_runtime()
            with self.assertRaises(SystemExit):
                verify(self.stage)
            self.receipt["files"].pop()
        row = self.receipt["files"][-1]
        data = (ROOT / row["path"]).read_bytes()
        (self.stage / row["path"]).write_bytes(data)
        row.update(bytes=len(data), sha256=hashlib.sha256(data).hexdigest())
        self.write_runtime()
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_release_electron_bridges_absence_must_match_inventory(self):
        retired = PACKAGE["ELECTRON_DESKTOP_BRIDGES"]
        updater = "src/bridge/windowsUpdaterVersion.js"
        self.assertIn(updater, retired)
        with self.assertRaisesRegex(SystemExit, "Electron updater bridge"):
            PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary,
                                                    self.owner_receipt, {updater: b"export {};"})
        originals = {self.stage / relative: (self.stage / relative).read_bytes() for relative in retired}
        verify = PACKAGE["verify_released_desktop_bridges_absent"]
        with self.assertRaisesRegex(SystemExit, "Electron desktop bridge"):
            verify(self.stage)
        for file in originals:
            file.unlink()
        with self.assertRaisesRegex(SystemExit, "Electron desktop bridge"):
            verify(self.stage)
        for file, data in originals.items():
            file.write_bytes(data)
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root,
                                                self.binary, self.owner_receipt,
                                                {**dict.fromkeys(retired),
                                                 **PACKAGE["desktop_core_release_modules"](),
                                                 PACKAGE["DESKTOP_PROJECT_HTTP_ACTIONS"]: PACKAGE["desktop_project_http_release_module"]()})
        verify(self.stage)
        runtime = json.loads(self.runtime.read_bytes())
        runtime["files"].append(next(row for row in self.receipt["files"] if row["path"] == updater))
        self.runtime.write_text(json.dumps(runtime))
        with self.assertRaisesRegex(SystemExit, "Electron desktop bridge"):
            verify(self.stage)
        runtime["files"].pop()
        self.runtime.write_text(json.dumps(runtime))
        for file, data in originals.items():
            file.write_bytes(data)
            with self.assertRaisesRegex(SystemExit, "Electron desktop bridge"):
                verify(self.stage)
            file.unlink()

    def seed_windows_only_helpers(self):
        for relative in (*PACKAGE["DEB_WINDOWS_COMPUTER_HELPERS"], *PACKAGE["DEB_WINDOWS_JOB_INPUTS"],
                         "src/windowsProcessJob.ts", "src/windowsProcessJobArtifacts.js",
                         "src/windows-process-job-licenses/LICENSE.TXT",
                         "src/windows-process-job-licenses/THIRD-PARTY-NOTICES.TXT"):
            data = (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

    def test_release_debian_retires_windows_uia_transport_without_changing_refusals(self):
        relative = PACKAGE["DEB_WINDOWS_UIA"]
        module = self.stage / relative
        stock = module.read_bytes()
        selected = PACKAGE["deb_windows_uia_module"]()
        self.assertGreater(len(stock) - len(selected), 16 * 1024)
        for name in (b"ensureProcess", b"powershell.exe", b"node:child_process", b"windows-uia-helper.ps1"):
            self.assertIn(name, stock)
            self.assertNotIn(name, selected)
        apply = PACKAGE["apply_release_action_modules"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        verify = PACKAGE["verify_released_windows_uia_payload"]
        with self.assertRaisesRegex(SystemExit, "exact unsupported behavior"):
            apply(*args, {relative: stock})
        apply(*args, {relative: selected})
        verify(self.stage)
        receipt = self.runtime.read_bytes()
        module.write_bytes(stock)
        alleged = json.loads(receipt)
        row = next(item for item in alleged["files"] if item["path"] == relative)
        row.update(bytes=len(stock), sha256=hashlib.sha256(stock).hexdigest())
        self.runtime.write_text(json.dumps(alleged))
        with self.assertRaisesRegex(SystemExit, "did not retire its Windows transport"):
            verify(self.stage)
        module.write_bytes(selected)
        self.runtime.write_bytes(receipt)
        alias = module.with_suffix(".runtime.js")
        alias.write_bytes(b"unexpected old compiled payload")
        with self.assertRaisesRegex(SystemExit, "did not retire its Windows transport"):
            verify(self.stage)
        alias.unlink()
        verify(self.stage)

        # No app, window, input, or clipboard. Execute the original explicit
        # Linux refusal and selected packaged bytes with opaque fake arguments.
        program = """
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {registerHooks} from 'node:module';
import {pathToFileURL} from 'node:url';
const [sourcePath, stagedPath] = process.argv.slice(1);
const stockUrl = pathToFileURL(sourcePath).href;
const selectedUrl = stockUrl + '?selected-debian';
const payload = fs.readFileSync(stagedPath);
registerHooks({load(url, context, next) {
  return url === selectedUrl
    ? {format:'module-typescript', source:payload, shortCircuit:true}
    : next(url, context);
}});
const bomb = () => { throw new Error('Unexpected subprocess or provider call'); };
const stock = (await import(stockUrl)).createWindowsUiaAdapter({platform:'linux', request:bomb, spawnProcess:bomb});
const selected = (await import(selectedUrl)).createWindowsUiaAdapter();
assert.deepEqual(Object.keys(selected), Object.keys(stock));
assert.equal(selected.engine, stock.engine);
assert.equal(selected.supported(), false);
assert.equal(Object.isFrozen(selected), true);
const aborted = new AbortController();
const reason = new Error('Inert cancellation');
aborted.abort(reason);
const dummy = Object.freeze({});
async function outcome(call) {
  try { return {value:await call()}; }
  catch (error) {
    if (error === reason) return {cancelled:true};
    return {name:error.name,message:error.message,code:error.code,
            retryable:error.retryable,requiresUserConfirmation:error.requiresUserConfirmation};
  }
}
for (const signal of [undefined, aborted.signal]) {
  for (const [name,args] of [
    ['warmup',[signal]], ['observe',['fixture',1,'auto',signal]],
    ['resolveAppTarget',['fixture',dummy,signal]], ['screenshotApp',['fixture',undefined,{signal}]],
    ['assertAppInputTarget',['fixture',dummy]], ['activate',['fixture',dummy,1,'auto',signal]],
    ['setValue',['fixture',dummy,'inert',1,signal]], ['shutdown',[]],
  ]) {
    assert.deepEqual(await outcome(() => selected[name](...args)), await outcome(() => stock[name](...args)), name);
  }
}
"""
        completed = subprocess.run(["node", "--input-type=module", "-e", program,
                                    str((ROOT / relative).resolve(strict=True)), str(module)],
                                   capture_output=True, text=True, check=False, timeout=6)
        self.assertEqual(completed.returncode, 0, completed.stderr)

    def test_release_windows_job_omission_checks_all_inputs_before_removal(self):
        self.seed_windows_only_helpers()
        paths = PACKAGE["DEB_WINDOWS_JOB_INPUTS"]
        self.assertEqual(set(paths), {"src/windows-process-job" + suffix for suffix in (
            "-host.exe", ".ps1", "-host.cs", "-host.csproj", "-host.manifest.json")})
        apply = PACKAGE["apply_release_action_modules"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        with self.assertRaisesRegex(SystemExit, "may only be removed"):
            apply(*args, {paths[0]: b"replacement"})
        original = self.runtime.read_bytes()
        selected = dict.fromkeys(paths)
        last = self.stage / paths[-1]
        data = last.read_bytes()
        last.write_bytes(data + b" ")
        with self.assertRaisesRegex(SystemExit, "differs from its source"):
            apply(*args, selected)
        self.assertTrue(all((self.stage / item).is_file() for item in paths))
        self.assertEqual(self.runtime.read_bytes(), original)
        last.write_bytes(data)
        tampered = json.loads(original)
        next(row for row in tampered["files"] if row["path"] == paths[-1])["bytes"] += 1
        self.runtime.write_text(json.dumps(tampered))
        with self.assertRaisesRegex(SystemExit, "differs from its receipt"):
            apply(*args, selected)
        self.assertTrue(all((self.stage / item).is_file() for item in paths))
        self.runtime.write_bytes(original)
        apply(*args, selected)
        self.assertFalse(any(os.path.lexists(self.stage / item) for item in paths))
        expected = json.loads(original)
        expected["files"] = [row for row in expected["files"] if row["path"] not in paths]
        self.assertEqual(json.loads(self.runtime.read_bytes()), expected)
        for row in expected["files"]:
            if row["path"].startswith("src/windows"):
                self.assertEqual((self.stage / row["path"]).read_bytes(), (ROOT / row["path"]).read_bytes())

    def test_release_windows_only_helpers_cannot_be_replaced_or_restored(self):
        self.seed_windows_only_helpers()
        paths = PACKAGE["DEB_WINDOWS_COMPUTER_HELPERS"]
        apply = PACKAGE["apply_release_action_modules"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        with self.assertRaisesRegex(SystemExit, "may only be removed"):
            apply(*args, {paths[0]: b"not a removal"})
        self.assertTrue(all((self.stage / path).is_file() for path in paths))
        retired = (*PACKAGE["ELECTRON_DESKTOP_BRIDGES"], *paths, *PACKAGE["DEB_WINDOWS_JOB_INPUTS"])
        apply(*args, {**dict.fromkeys(retired),
                      **PACKAGE["desktop_core_release_modules"](),
                      PACKAGE["DESKTOP_PROJECT_HTTP_ACTIONS"]: PACKAGE["desktop_project_http_release_module"]()})
        verify = PACKAGE["verify_released_desktop_bridges_absent"]
        verify(self.stage)
        restored = self.stage / paths[0]
        restored.write_bytes((ROOT / paths[0]).read_bytes())
        with self.assertRaisesRegex(SystemExit, "retained a Windows-only Computer helper"):
            verify(self.stage)
        restored.unlink()
        original = self.runtime.read_bytes()
        receipt = json.loads(original)
        receipt["files"].append({"path": paths[0]})
        self.runtime.write_text(json.dumps(receipt))
        with self.assertRaisesRegex(SystemExit, "retained a Windows-only Computer helper"):
            verify(self.stage)
        self.runtime.write_bytes(original)
        for relative in PACKAGE["DEB_WINDOWS_JOB_INPUTS"]:
            restored = self.stage / relative
            restored.symlink_to("missing-job-input")
            with self.assertRaisesRegex(SystemExit, "retained a Windows job controller input"):
                verify(self.stage)
            restored.unlink()
            receipt = json.loads(original)
            receipt["files"].append({"path": relative})
            self.runtime.write_text(json.dumps(receipt))
            with self.assertRaisesRegex(SystemExit, "retained a Windows job controller input"):
                verify(self.stage)
            self.runtime.write_bytes(original)
        for relative in PACKAGE["DEB_WINDOWS_PTY_JS"]:
            restored = self.stage / relative
            restored.parent.mkdir(parents=True, exist_ok=True)
            restored.write_bytes(b"restored Windows-only PTY fixture")
            with self.assertRaisesRegex(SystemExit, "retained a Windows-only node-pty module"):
                verify(self.stage)
            restored.unlink()
            receipt = json.loads(original)
            receipt["files"].append({"path": relative})
            self.runtime.write_text(json.dumps(receipt))
            with self.assertRaisesRegex(SystemExit, "retained a Windows-only node-pty module"):
                verify(self.stage)
            self.runtime.write_bytes(original)
        verify(self.stage)

    def test_release_desktop_core_removes_only_its_electron_adapter_registration(self):
        replacements = PACKAGE["desktop_core_release_modules"]()
        adapter, barrel, metadata = PACKAGE["ELECTRON_CORE_DESKTOP"]
        originals = {relative: (ROOT / relative).read_bytes() for relative in replacements}
        self.assertIsNone(replacements[adapter])
        self.assertTrue(originals[barrel].startswith(replacements[barrel]))
        self.assertEqual(replacements[barrel].count(b"from './runtime.ts';"), 2)
        original_metadata = json.loads(originals[metadata])
        self.assertEqual(original_metadata["exports"].pop("./desktop-operations"), "./desktop-operations.ts")
        self.assertEqual(json.loads(replacements[metadata]), original_metadata)
        apply = PACKAGE["apply_release_action_modules"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        for relative in (barrel, metadata):
            with self.assertRaisesRegex(SystemExit, "exact Electron desktop registration"):
                apply(*args, {adapter: None, relative: b"unrelated replacement"})
            self.assertEqual((self.stage / adapter).read_bytes(), originals[adapter])
        apply(*args, {**dict.fromkeys(PACKAGE["ELECTRON_DESKTOP_BRIDGES"]), **replacements,
                      PACKAGE["DESKTOP_PROJECT_HTTP_ACTIONS"]: PACKAGE["desktop_project_http_release_module"]()})
        verify = PACKAGE["verify_released_desktop_bridges_absent"]
        verify(self.stage)
        inventory = self.runtime.read_bytes()
        for relative in (barrel, metadata):
            file = self.stage / relative
            file.write_bytes(originals[relative])
            with self.assertRaisesRegex(SystemExit, "Electron desktop registration"):
                verify(self.stage)
            file.write_bytes(replacements[relative])
            tampered = json.loads(inventory)
            next(row for row in tampered["files"] if row["path"] == relative)["sha256"] = "0" * 64
            self.runtime.write_text(json.dumps(tampered))
            with self.assertRaisesRegex(SystemExit, "Electron desktop registration"):
                verify(self.stage)
            self.runtime.write_bytes(inventory)
        verify(self.stage)

    def test_debian_project_http_handlers_keep_the_exact_standalone_refusals(self):
        relative = PACKAGE["DESKTOP_PROJECT_HTTP_ACTIONS"]
        module = self.stage / relative
        stock = module.read_bytes()
        selected = PACKAGE["desktop_project_http_release_module"]()
        for marker in (b"ctx.options.getProjectFileAccess", b"ctx.options.openProjectFolder"):
            self.assertIn(marker, stock)
            self.assertNotIn(marker, selected)
        unchanged = b"async function handleWorkspaceChecks("
        self.assertEqual(stock.partition(unchanged)[2], selected.partition(unchanged)[2])
        apply = PACKAGE["apply_release_action_modules"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        with self.assertRaisesRegex(SystemExit, "exact Electron callbacks"):
            apply(*args, {relative: stock})
        apply(*args, {**dict.fromkeys(PACKAGE["ELECTRON_DESKTOP_BRIDGES"]),
                      **PACKAGE["desktop_core_release_modules"](), relative: selected})
        PACKAGE["verify_released_desktop_bridges_absent"](self.stage)
        # Execute the exact packaged handlers and sendJson with only inert
        # Work dependencies. Neither the installed profile nor the display is used.
        for dependency in ("src/http/io.ts", "src/contracts/errors.ts"):
            target = self.stage / dependency
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes((ROOT / dependency).read_bytes())
        (self.stage / "src/core/dashboard-actions.ts").write_text("""
export function controlDashboardTask() { throw new Error('Unexpected Work effect'); }
export function runWorkspaceValidation() { throw new Error('Unexpected workspace effect'); }
export function workspacePathPreflight() { throw new Error('Unexpected path effect'); }
""")
        (self.stage / "package.json").write_text('{"type":"module"}')
        program = r"""
import assert from 'node:assert/strict';
const {handleProjectFileAccess, handleOpenFolder} = await import('./src/http/dashboardActions.ts');
for (const [handler, search, status, body] of [
    [handleProjectFileAccess, '', 200, {state:'unsupported'}],
    [handleProjectFileAccess, '?workspace=not-accepted', 400, {state:'unavailable'}],
    [handleOpenFolder, '', 200, {ok:false, unsupported:true,
        error:'Opening folders is only available in the Rel.AI desktop app.'}],
]) {
  const noHost = new Proxy({}, {get() { throw new Error('Unexpected desktop host access'); }});
  const result = {};
  await handler({options:noHost, req:noHost, parsed:{search}, res:{
    writeHead(code, headers) { result.status = code; result.headers = headers; },
    end(payload) { result.body = payload; }
  }});
  assert.equal(result.status, status);
  assert.equal(result.body, JSON.stringify(body) + '\n');
  assert.equal(result.headers['Content-Type'], 'application/json; charset=utf-8');
}
"""
        completed = subprocess.run(["node", "--input-type=module", "-e", program],
                                   cwd=self.stage, capture_output=True, text=True, check=False, timeout=5)
        self.assertEqual(completed.returncode, 0, completed.stderr)
        # Matching malicious/unintended inventory bytes do not satisfy the
        # known selected payload after legacy code is restored.
        module.write_bytes(stock)
        receipt = json.loads(self.runtime.read_bytes())
        row = next(entry for entry in receipt["files"] if entry["path"] == relative)
        row.update(bytes=len(stock), sha256=hashlib.sha256(stock).hexdigest())
        self.runtime.write_text(json.dumps(receipt))
        with self.assertRaisesRegex(SystemExit, "Electron desktop callbacks"):
            PACKAGE["verify_released_desktop_bridges_absent"](self.stage)

    def test_debian_native_webview_retires_only_electron_bootstrap(self):
        apply = PACKAGE["apply_release_action_modules"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        verify = PACKAGE["verify_released_dashboard_bootstrap_payload"]
        selected = PACKAGE["dashboard_bootstrap_release_modules"]()
        auth = PACKAGE["DEB_DASHBOARD_AUTH"]
        sessions = PACKAGE["DEB_DASHBOARD_SESSIONS"]
        original = {path: (ROOT / path).read_bytes() for path in selected}
        with self.assertRaisesRegex(SystemExit, "exact Electron dashboard bootstrap"):
            apply(*args, {**selected, auth: original[auth]})
        apply(*args, selected)
        verify(self.stage)
        receipt = self.runtime.read_bytes()
        for relative, stock in original.items():
            module = self.stage / relative
            module.write_bytes(stock)
            tampered = json.loads(receipt)
            row = next(row for row in tampered["files"] if row["path"] == relative)
            row.update(bytes=len(stock), sha256=hashlib.sha256(stock).hexdigest())
            self.runtime.write_text(json.dumps(tampered))
            with self.assertRaisesRegex(SystemExit, "retained an Electron dashboard bootstrap"):
                verify(self.stage)
            module.write_bytes(selected[relative])
            self.runtime.write_bytes(receipt)
        verify(self.stage)

        # Use the actual selected authorization and session modules; only a
        # plain in-memory HTTP response and artificial tokens enter the test.
        (self.stage / "package.json").write_text('{"type":"module"}')
        (self.stage / "node_modules").mkdir()
        (self.stage / "node_modules/lru-cache").symlink_to((ROOT / "node_modules/lru-cache").resolve(strict=True))
        program = r"""
import assert from 'node:assert/strict';
import * as sessions from './src/http/dashboardSessions.ts';
import {isDashboardAuthorized} from './src/http/auth.ts';
const token = 'synthetic-fixture-only';
function admit(route, cookie = '', configured = token) {
  let setCookie;
  const res = {setHeader(name, val) { assert.equal(name, 'Set-Cookie'); setCookie = val; }};
  const allowed = isDashboardAuthorized({headers: {cookie}}, new URL(route, 'http://127.0.0.1'), {token:configured}, res);
  return {allowed, setCookie};
}
assert.equal(sessions.createDashboardBootstrap, undefined);
assert.equal(sessions.consumeDashboardBootstrap, undefined);
for (const route of ['/dashboard', '/dashboard?token=wrong', '/api/tools?token=' + token,
                     '/dashboard?bootstrap=retired-fixture&token=' + token]) {
  assert.deepEqual(admit(route), {allowed:false,setCookie:undefined});
}
const {allowed,setCookie} = admit('/dashboard?bootstrap=&token=' + token);
assert.equal(allowed, true);
assert.match(setCookie, /^relai_dashboard_session=[A-Za-z0-9_-]{43}; HttpOnly; SameSite=Strict; Path=\/; Max-Age=43200$/);
const cookie = setCookie.split(';', 1)[0];
assert.equal(admit('/api/tools', cookie).allowed, true);
assert.equal(admit('/dashboard?bootstrap=retired-fixture', cookie).allowed, true);
assert.deepEqual(admit('/api/tools', cookie, 'rotated-fixture'), {allowed:false,setCookie:undefined});
sessions.clearDashboardSessions();
assert.deepEqual(admit('/api/tools', cookie), {allowed:false,setCookie:undefined});
"""
        completed = subprocess.run(["node", "--input-type=module", "-e", program],
                                   cwd=self.stage, capture_output=True, text=True, check=False, timeout=5)
        self.assertEqual(completed.returncode, 0, completed.stderr)

    def test_native_git_status_requires_the_complete_visible_version(self):
        match = SMOKE["match_ui"]
        expected = {"git version 2.43.0"}
        self.assertEqual(match("Git CLI Passed git version 2.43.0", expected), expected)
        self.assertEqual(match("Git CLI Passed git version 2.43.0.1", expected), set())

    def test_compose_registration_rejects_restored_legacy_owner(self):
        modules = PACKAGE["compose_release_modules"]()
        relative, file, data = self.seed_compose()
        self.assertEqual(modules, {relative: b"export { composeTools } from '../mcp/installedCompose.js';\n"})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_compose_payload"]
        verify(self.stage)
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def seed_inspect_readiness(self):
        for relative in ("src/repository/intelligence/publicSymbol.js", "src/repository/intelligence/publicHover.js",
                         "src/repository/intelligence/publicTrace.js",
                         "src/repository/intelligence/publicDefinition.js", "src/repository/intelligence/publicReferences.js", "src/repository/intelligence/publicImplementation.js",
                         "src/repository/intelligence/publicImpact.js",
                         "src/repository/intelligence/publicRelated.js", "src/repository/intelligence/publicArchitecture.js", "src/repository/intelligence/publicAudit.js",
                         "src/repository/intelligence/publicSemantic.js", "src/repository/intelligence/publicReadiness.js"):
            data = (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()
        return relative, file, data

    def test_inspect_readiness_replaces_only_the_public_registration(self):
        relative, file, data = self.seed_inspect_readiness()
        modules = PACKAGE["inspect_readiness_release_modules"]()
        symbol = "src/repository/intelligence/publicSymbol.js"
        trace = "src/repository/intelligence/publicTrace.js"
        hover = "src/repository/intelligence/publicHover.js"
        definition = "src/repository/intelligence/publicDefinition.js"
        references = "src/repository/intelligence/publicReferences.js"
        impact = "src/repository/intelligence/publicImpact.js"
        implementation = "src/repository/intelligence/publicImplementation.js"
        related = "src/repository/intelligence/publicRelated.js"
        architecture = "src/repository/intelligence/publicArchitecture.js"
        audit = "src/repository/intelligence/publicAudit.js"
        semantic = "src/repository/intelligence/publicSemantic.js"
        self.assertEqual(set(modules), {relative, symbol, trace, hover, definition, references, implementation, impact, related, architecture, audit, semantic})
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_inspect_readiness_payload"]
        verify(self.stage)
        selected = self.stage / hover
        self.assertEqual(selected.read_bytes(), b"export { inspectHover } from '../../mcp/installedInspectHover.js';\n")
        selected.write_bytes((ROOT / hover).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[hover])
        selected = self.stage / references
        self.assertEqual(selected.read_bytes(), b"export { inspectReferences } from '../../mcp/installedInspectReferences.js';\n")
        selected.write_bytes((ROOT / references).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[references])
        selected = self.stage / definition
        self.assertEqual(selected.read_bytes(), b"export { inspectDefinition } from '../../mcp/installedInspectHover.js';\n")
        selected.write_bytes((ROOT / definition).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[definition])
        selected = self.stage / implementation
        self.assertEqual(selected.read_bytes(), b"export { inspectImplementation } from '../../mcp/installedInspectHover.js';\n")
        selected.write_bytes((ROOT / implementation).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[implementation])
        selected = self.stage / impact
        self.assertEqual(selected.read_bytes(), b"export { inspectImpact } from '../../mcp/installedInspectImpact.js';\n")
        selected.write_bytes((ROOT / impact).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[impact])
        selected = self.stage / related
        self.assertEqual(selected.read_bytes(), b"export { inspectRelated } from '../../mcp/installedInspectRelated.js';\n")
        selected.write_bytes((ROOT / related).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[related])
        selected = self.stage / architecture
        self.assertEqual(selected.read_bytes(), b"export { inspectArchitecture } from '../../mcp/installedInspectArchitecture.js';\n")
        selected.write_bytes((ROOT / architecture).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[architecture])
        selected = self.stage / audit
        self.assertEqual(selected.read_bytes(), b"export { inspectAudit } from '../../mcp/installedInspectAudit.js';\n")
        selected.write_bytes((ROOT / audit).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[audit])
        selected = self.stage / semantic
        self.assertEqual(selected.read_bytes(), b"export { runSemanticSearch } from '../../mcp/installedSemanticSearch.js';\n")
        selected.write_bytes((ROOT / semantic).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[semantic])
        selected = self.stage / symbol
        self.assertEqual(selected.read_bytes(), b"export { inspectSymbol } from '../../mcp/installedInspectSymbol.js';\n")
        selected.write_bytes((ROOT / symbol).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[symbol])
        selected = self.stage / trace
        self.assertEqual(selected.read_bytes(), b"export { inspectTrace } from '../../mcp/installedInspectTrace.js';\n")
        selected.write_bytes((ROOT / trace).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        selected.write_bytes(modules[trace])
        self.assertEqual(file.read_bytes(), b"export { inspectReadiness } from '../../mcp/installedInspectReadiness.js';\n")
        file.write_bytes(data)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def seed_process_actions(self):
        for relative in ("src/mcp/installedProcessListOwnership.js", "src/bridge/legacyProcessList.js",
                         "src/mcp/installedProcessReadOwnership.js", "src/bridge/legacyProcessRead.js",
                         PACKAGE["PROCESS_READ_HOST"],
                         "src/mcp/installedProcessWriteOwnership.js", "src/bridge/legacyProcessWrite.js",
                         "src/mcp/installedProcessStartOwnership.js", "src/bridge/legacyProcessStart.js",
                         "src/mcp/installedProcessStopOwnership.js", "src/bridge/legacyProcessStop.js"):
            data = (ROOT / relative).read_bytes()
            (self.stage / relative).write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

    def seed_replay(self):
        for relative in (PACKAGE["REPLAY_MODULE"], PACKAGE["REPLAY_CHECKSUM"], *PACKAGE["REPLAY_EFFECTS"],
                         *PACKAGE["DEB_CHANGES_CALLERS"], PACKAGE["REPLAY_PROJECTION"]):
            data = (ROOT / relative).read_bytes() if relative.endswith((".js", ".ts")) else b"\0asm\1\0\0\0"
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

    def test_process_actions_reseal_the_fixed_owners_without_legacy_effects(self):
        self.seed_process_actions()
        select = PACKAGE["declare_installed_process_owners"]
        verify = PACKAGE["verify_released_process_payload"]
        bridge = self.stage / PACKAGE["PROCESS_LIST_ADAPTER"]
        marker = self.stage / PACKAGE["PROCESS_LIST_MODULE"]
        prior = bridge.read_bytes()
        bridge.write_bytes(b"unsealed")
        with self.assertRaises(SystemExit):
            select(self.stage, self.resource_root, self.binary, self.owner_receipt)
        self.assertIn(b"unselected", marker.read_bytes())
        bridge.write_bytes(prior)
        select(self.stage, self.resource_root, self.binary, self.owner_receipt)
        self.assertEqual(marker.read_bytes(), b"export const INSTALLED_PROCESS_LIST_OWNER = 'linux-x64-deb-rust';\n")
        self.assertIn(b"LEGACY_PROCESS_LIST_OWNER_REMOVED", bridge.read_bytes())
        self.assertNotIn(b"projectNativeProcessList", bridge.read_bytes())
        write = self.stage / PACKAGE["PROCESS_WRITE_RETIRED"]
        self.assertEqual((self.stage / PACKAGE["PROCESS_WRITE_MODULE"]).read_bytes(), PACKAGE["DEB_PROCESS_WRITE"])
        self.assertFalse(os.path.lexists(write))
        write.write_bytes((ROOT / PACKAGE["PROCESS_WRITE_RETIRED"]).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        write.unlink()
        start = self.stage / PACKAGE["PROCESS_START_RETIRED"]
        self.assertEqual((self.stage / PACKAGE["PROCESS_START_MODULE"]).read_bytes(), PACKAGE["DEB_PROCESS_START"])
        self.assertFalse(os.path.lexists(start))
        start.write_bytes((ROOT / PACKAGE["PROCESS_START_RETIRED"]).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        start.unlink()
        stop = self.stage / PACKAGE["PROCESS_STOP_RETIRED"]
        self.assertEqual((self.stage / PACKAGE["PROCESS_STOP_MODULE"]).read_bytes(), PACKAGE["DEB_PROCESS_STOP"])
        self.assertFalse(os.path.lexists(stop))
        stop.write_bytes((ROOT / PACKAGE["PROCESS_STOP_RETIRED"]).read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        stop.unlink()
        read = self.stage / PACKAGE["PROCESS_READ_ADAPTER"]
        manager = self.stage / PACKAGE["PROCESS_READ_HOST"]
        self.assertEqual((self.stage / PACKAGE["PROCESS_READ_MODULE"]).read_bytes(), PACKAGE["DEB_PROCESS_READ"])
        self.assertFalse(os.path.lexists(read))
        original = (ROOT / PACKAGE["PROCESS_READ_HOST"]).read_bytes()
        selected = manager.read_bytes()
        self.assertIn(b"function readManagedProcess(", original)
        self.assertNotRegex(selected, rb"\blegacyProcessRead\b|\breadManagedProcess\b|\bINSTALLED_PROCESS_READ_OWNER\b")
        for start, end in (
            (b"async function observeProcessRead(", b"async function readManagedProcessAsync("),
            (b"function readManagedProcessLogRange(", b"function sampleManagedProcessMemory("),
        ):
            self.assertIn(start, selected)
            self.assertEqual(original.split(start, 1)[1].split(end, 1)[0],
                             selected.split(start, 1)[1].split(end, 1)[0])
        read.write_bytes((ROOT / PACKAGE["PROCESS_READ_ADAPTER"]).read_bytes())
        with self.assertRaisesRegex(SystemExit, "superseded Node Process Read owner"):
            verify(self.stage)
        read.unlink()
        receipt = self.runtime.read_bytes()
        claimed = json.loads(receipt)
        claimed["files"].append(next(row for row in self.receipt["files"] if row["path"] == PACKAGE["PROCESS_READ_ADAPTER"]))
        self.runtime.write_text(json.dumps(claimed))
        with self.assertRaisesRegex(SystemExit, "superseded Node Process Read owner"):
            verify(self.stage)
        self.runtime.write_bytes(receipt)
        manager.write_bytes(original)
        with self.assertRaisesRegex(SystemExit, "Process Read owner and shared host"):
            verify(self.stage)
        manager.write_bytes(selected)
        self.assertEqual(self.module.read_bytes(), UNSELECTED)
        verify(self.stage)
        bridge.write_bytes(prior)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_normal_checkpoint_and_replay_retire_both_legacy_owners(self):
        self.seed_replay()
        select = PACKAGE["declare_installed_replay_owner"]
        verify = PACKAGE["verify_released_replay_payload"]
        adapter = self.stage / PACKAGE["REPLAY_EFFECTS"][0]
        finite = PACKAGE["REPLAY_FINITE_ADAPTER"]
        native = self.stage / finite
        original_finite = (ROOT / finite).read_bytes()
        old = adapter.read_bytes()
        native.write_bytes(b"unsealed")
        with self.assertRaises(SystemExit):
            select(self.stage, self.resource_root, self.binary, self.owner_receipt)
        self.assertEqual(adapter.read_bytes(), old)
        native.write_bytes(original_finite)
        with self.assertRaises(SystemExit):
            select(self.stage, PACKAGE["RESOURCE_ROOT"], self.binary, self.owner_receipt)
        select(self.stage, self.resource_root, self.binary, self.owner_receipt)
        self.assertEqual(self.module.read_bytes(), UNSELECTED)
        self.assertEqual((self.stage / PACKAGE["REPLAY_MODULE"]).read_bytes(), PACKAGE["DEB_REPLAY"])
        verify(self.stage)
        entries = {row["path"]: row for row in json.loads(self.runtime.read_bytes())["files"]}
        for name in [PACKAGE["REPLAY_CHECKSUM"], PACKAGE["REPLAY_PROJECTION"]]:
            self.assertNotIn(name, entries)
            self.assertFalse((self.stage / name).exists())
        self.assertNotIn(b"import", adapter.read_bytes())
        self.assertIn(b"LEGACY_REPLAY_OWNER_REMOVED", adapter.read_bytes())
        self.assertEqual(entries[adapter.relative_to(self.stage).as_posix()]["sha256"],
                         hashlib.sha256(adapter.read_bytes()).hexdigest())
        self.assertNotIn(finite, entries)
        self.assertFalse(os.path.lexists(native))
        native.write_bytes(original_finite)
        with self.assertRaisesRegex(SystemExit, "superseded finite Replay projector"):
            verify(self.stage)
        native.unlink()
        sealed = self.runtime.read_bytes()
        claimed = json.loads(sealed)
        claimed["files"].append(next(row for row in self.receipt["files"] if row["path"] == finite))
        self.runtime.write_text(json.dumps(claimed))
        with self.assertRaisesRegex(SystemExit, "superseded finite Replay projector"):
            verify(self.stage)
        self.runtime.write_bytes(sealed)
        verify(self.stage)
        self.assertEqual(set(PACKAGE["DEB_CHANGES_RETIRED"]),
                         {*PACKAGE["TIDY_RETIRED"], "src/bridge/legacyPublicDiff.js",
                          "src/reviewCheckpointIssuer.js"})
        for relative in PACKAGE["DEB_CHANGES_RETIRED"]:
            file = self.stage / relative
            self.assertFalse(os.path.lexists(file))
            self.assertNotIn(relative, entries)
            file.write_bytes((ROOT / relative).read_bytes())
            with self.assertRaisesRegex(SystemExit, "still contains a superseded Node Changes module"):
                verify(self.stage)
            file.unlink()
            receipt = self.runtime.read_bytes()
            runtime = json.loads(receipt)
            runtime["files"].append({"path": relative})
            self.runtime.write_text(json.dumps(runtime))
            with self.assertRaisesRegex(SystemExit, "still contains a superseded Node Changes module"):
                verify(self.stage)
            self.runtime.write_bytes(receipt)
        for relative in PACKAGE["DEB_CHANGES_CALLERS"]:
            payload = (self.stage / relative).read_bytes()
            self.assertEqual(entries[relative]["sha256"], hashlib.sha256(payload).hexdigest())
            self.assertNotIn(b"workspaceTidy", payload)
            self.assertNotIn(b"legacyTidy", payload)
            self.assertNotEqual((ROOT / relative).read_bytes(), payload)
        handler = (self.stage / PACKAGE["CHANGES_HANDLER"]).read_bytes()
        for operation in (b"Plan", b"Run"):
            self.assertIn(b"return invokeInstalledTidy" + operation + b"(config, workspace, args, context);", handler)
        self.assertNotIn(b"legacyPublicDiff", handler)
        self.assertIn(b"const reviewArgs = withTaskOwnedReviewContext(config, workspace, args, context);\n"
                      b"    const { invokeInstalledDiff } = await import('../mcp/installedRustActions.ts');\n"
                      b"    return invokeInstalledDiff(config, workspace, reviewArgs, context);", handler)
        # Retire only the public Node issuer. The same bounded Diff
        # observation travels to Rust, and the separate Replay path survives.
        stock_handler = (ROOT / PACKAGE["CHANGES_HANDLER"]).read_bytes()
        checkpoint = rb"(?ms)^  reviewCheckpoint:.*?(?=^  \w+:|^\}\);)"
        prior = re.findall(checkpoint, stock_handler)
        current = re.findall(checkpoint, handler)
        self.assertEqual((len(prior), len(current)), (1, 1))
        prefix, boundary, _ = prior[0].partition(b"    if (isInstalledRustBinding")
        self.assertTrue(boundary and current[0].startswith(prefix))
        self.assertIn(b"signal => relaiDiff(workspace, config, reviewArgs, {...context,signal}));", current[0])
        self.assertNotIn(b"createReviewCheckpoint", handler)
        self.assertNotIn(b"const review = await relaiDiff", current[0])
        replay = b"export { replayReviewCheckpoint, replayReviewCheckpointAsync } from './legacyReviewReplay.js';"
        checkpoint_barrel = self.stage / PACKAGE["CHECKPOINT_BARREL"]
        self.assertIn(replay, (ROOT / PACKAGE["CHECKPOINT_BARREL"]).read_bytes())
        self.assertIn(replay, checkpoint_barrel.read_bytes())
        self.assertNotIn(b"reviewCheckpointIssuer", checkpoint_barrel.read_bytes())
        facts_path = PACKAGE["TIDY_OBSERVATIONS"]
        original = (ROOT / facts_path).read_bytes().partition(b"export async function readTidyFacts")[2]
        selected = (self.stage / facts_path).read_bytes().partition(b"export async function readTidyFacts")[2]
        self.assertEqual(selected, original.partition(b"\nasync function readTidyOwnership")[0])
        caller = self.stage / PACKAGE["CHANGES_HANDLER"]
        current = caller.read_bytes()
        caller.write_bytes((ROOT / PACKAGE["CHANGES_HANDLER"]).read_bytes())
        with self.assertRaisesRegex(SystemExit, "changed a sealed canonical Changes caller"):
            verify(self.stage)
        caller.write_bytes(current)
        adapter.write_bytes(old)
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def seed_workspace_queue(self):
        owner_name, artifact_name = PACKAGE["WORKSPACE_QUEUE_MODULE"], PACKAGE["WORKSPACE_QUEUE_ARTIFACT"]
        owner, artifact = self.stage / owner_name, self.stage / artifact_name
        old = (ROOT / owner_name).read_bytes()
        owner.write_bytes(old)
        self.receipt = json.loads(self.runtime.read_bytes())
        self.receipt["files"].append({"path": owner_name, "bytes": len(old),
            "sha256": hashlib.sha256(old).hexdigest(), "executable": False})
        self.write_runtime()
        payload = b"\0asm\1\0\0\0\0\1\0"
        sha = hashlib.sha256(payload).hexdigest()
        declaration = ("import { createWorkspaceQueueState as native } from './nativeWorkspaceQueueState.js';\n"
                       "export function createWorkspaceQueueState() { return native('" + sha + "'); }\n").encode()
        def build(*command):
            self.assertEqual(command[:3], ("node", "--input-type=module", "--eval"))
            self.assertEqual(command[-1], str(self.stage))
            self.assertIn("buildWorkspaceQueueWasm({outputRoot:process.argv[1]})", command[-2])
            artifact.parent.mkdir(parents=True)
            artifact.write_bytes(payload)
            return json.dumps({"assetPath": artifact_name, "size": len(payload), "sha256": sha,
                               "abiVersion": 1, "declaration": declaration.decode()})

        return owner, artifact, old, declaration, payload, build

    def test_workspace_queue_release_stage_reseals_only_the_measured_owner(self):
        self.apply()
        owner, artifact, old, declaration, payload, build = self.seed_workspace_queue()
        stage = PACKAGE["stage_released_workspace_queue"]
        verify = PACKAGE["verify_released_workspace_queue_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        unrelated = (self.stage / "unrelated.txt").read_bytes()
        with mock.patch.dict(stage.__globals__, run=mock.Mock(side_effect=build)) as globals_:
            stage(*args)
            globals_["run"].assert_called_once()
            with self.assertRaisesRegex(SystemExit, "no prebuilt queue asset"):
                stage(*args)
            globals_["run"].assert_called_once()
        verify(self.stage, declaration, payload)
        self.assertEqual((self.stage / "unrelated.txt").read_bytes(), unrelated)
        owner.write_bytes(old)
        with self.assertRaisesRegex(SystemExit, "sole Workspace Queue owner"):
            verify(self.stage, declaration, payload)
        owner.write_bytes(declaration)
        artifact.write_bytes(payload + b"x")
        with self.assertRaisesRegex(SystemExit, "sole Workspace Queue owner"):
            verify(self.stage, declaration, payload)
        artifact.write_bytes(payload)
        bad_receipt = json.loads(self.runtime.read_bytes())
        bad_receipt["files"].append(next(row for row in bad_receipt["files"]
                                          if row["path"] == PACKAGE["WORKSPACE_QUEUE_ARTIFACT"]))
        self.runtime.write_text(json.dumps(bad_receipt))
        with self.assertRaisesRegex(SystemExit, "sole Workspace Queue owner"):
            verify(self.stage, declaration, payload)

    def local_bearer_build_fixture(self):
        relative, asset_name = PACKAGE["LOCAL_BEARER_MODULE"], PACKAGE["LOCAL_BEARER_WASM"]
        owner, asset = self.stage / relative, self.stage / asset_name
        source = owner.read_bytes()
        payload = b"\0asm\1\0\0\0\0\1\0"
        sha = hashlib.sha256(payload).hexdigest()
        declaration = source.replace(b"const LOCAL_MCP_BEARER_SHA256 = null;",
                                     b"const LOCAL_MCP_BEARER_SHA256 = '" + sha.encode("ascii") + b"';")

        def build(*command):
            self.assertEqual(command[:3], ("node", "--input-type=module", "--eval"))
            self.assertIn("stageConfiguredLocalBearer", command[-3])
            scratch = Path(command[-2])
            self.assertNotEqual(scratch, self.stage)
            self.assertEqual(Path(command[-1]), ROOT)
            self.assertEqual((scratch / relative).read_bytes(), source)
            self.assertEqual(owner.read_bytes(), source)
            (scratch / asset_name).parent.mkdir(parents=True)
            (scratch / asset_name).write_bytes(payload)
            (scratch / relative).write_bytes(declaration)
            return json.dumps({"asset": asset_name, "size": len(payload), "sha256": sha, "abi": 1, "owner": relative})

        return owner, asset, source, declaration, payload, build

    def test_local_bearer_reuses_the_sealed_builder_only_for_release_debian(self):
        stage = PACKAGE["stage_released_local_bearer"]
        verify = PACKAGE["verify_released_local_bearer_payload"]
        owner, asset, source, declaration, payload, build = self.local_bearer_build_fixture()
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        with mock.patch.dict(stage.__globals__, run=mock.Mock(side_effect=build)) as globals_:
            with self.assertRaisesRegex(SystemExit, "selected release DEB"):
                stage(*args)
            globals_["run"].assert_not_called()
        self.apply()
        with mock.patch.dict(stage.__globals__, run=mock.Mock(side_effect=build)) as globals_:
            stage(*args)
            with self.assertRaisesRegex(SystemExit, "no prebuilt bearer asset"):
                stage(*args)
            globals_["run"].assert_called_once()
        self.assertEqual(owner.read_bytes(), declaration)
        self.assertEqual(verify(self.stage, payload), hashlib.sha256(payload).hexdigest())
        unrelated = self.stage / "unrelated.txt"
        self.assertEqual(unrelated.read_bytes(), b"unchanged")
        core = self.stage / PACKAGE["LOCAL_BEARER_CORE"]
        self.assertEqual(core.read_bytes(), (ROOT / PACKAGE["LOCAL_BEARER_CORE"]).read_bytes())
        for missing_or_changed in (None, payload + b"x"):
            asset.unlink()
            if missing_or_changed is not None:
                asset.write_bytes(missing_or_changed)
            with self.assertRaises(SystemExit):
                verify(self.stage, payload)
            asset.write_bytes(payload)
        owner.write_bytes(source)
        with self.assertRaisesRegex(SystemExit, "changed its local Bearer owner or receipt"):
            verify(self.stage, payload)
        owner.write_bytes(declaration)
        duplicate = json.loads(self.runtime.read_bytes())
        duplicate["files"].append(next(row for row in duplicate["files"] if row["path"] == PACKAGE["LOCAL_BEARER_WASM"]))
        self.runtime.write_text(json.dumps(duplicate))
        with self.assertRaisesRegex(SystemExit, "changed its local Bearer owner or receipt"):
            verify(self.stage, payload)

    def public_catalog_build_fixture(self):
        relative, retired, asset_name = (PACKAGE[key] for key in
            ("PUBLIC_CATALOG_MODULE", "PUBLIC_CATALOG_RETIRED", "PUBLIC_CATALOG_WASM"))
        owner, compactor, asset = (self.stage / name for name in (relative, retired, asset_name))
        stock_owner, stock_compactor = owner.read_bytes(), compactor.read_bytes()
        payload = b"\0asm\1\0\0\0\0\1\0"
        sha = hashlib.sha256(payload).hexdigest()
        declaration = f"// inert test-only catalog fixture, not a loader\n// {sha}\n".encode()

        def build(*command):
            self.assertEqual(command[:3], ("node", "--input-type=module", "--eval"))
            self.assertIn("{prepareOnly:true}", command[-3])
            self.assertEqual(Path(command[-2]), self.stage)
            self.assertEqual(Path(command[-1]), ROOT)
            self.assertEqual(owner.read_bytes(), stock_owner)
            self.assertEqual(compactor.read_bytes(), stock_compactor)
            asset.parent.mkdir(parents=True)
            asset.write_bytes(payload)
            return json.dumps({"asset": asset_name, "size": len(payload), "sha256": sha, "abi": 1,
                               "owner": relative, "retired": [retired], "source": declaration.decode()})

        return owner, compactor, asset, declaration, payload, stock_compactor, build

    def dashboard_catalog_build_fixture(self):
        relative, name = PACKAGE["DASHBOARD_CATALOG_MODULE"], PACKAGE["DASHBOARD_CATALOG_WASM"]
        owner, asset = self.stage / relative, self.stage / name
        stock = owner.read_bytes()
        payload = b"\0asm\1\0\0\0\0\2\1a"
        sha = hashlib.sha256(payload).hexdigest()
        declaration = subprocess.check_output(["node", "--input-type=module", "--eval", """
import { dashboardToolCatalogOwner } from './scripts/packaged-public-tool-catalog.mjs';
import fs from 'node:fs';
process.stdout.write(dashboardToolCatalogOwner(fs.readFileSync(0, 'utf8'), process.argv[1]));
""", sha], input=stock, cwd=ROOT)

        def build(*command):
            self.assertIn("stageDashboardToolCatalog", command[-3])
            self.assertIn("{prepareOnly:true}", command[-3])
            self.assertEqual(Path(command[-2]), self.stage)
            self.assertEqual(Path(command[-1]), ROOT)
            self.assertEqual(owner.read_bytes(), stock)
            self.assertFalse((self.stage / PACKAGE["PUBLIC_CATALOG_RETIRED"]).exists())
            asset.parent.mkdir(parents=True)
            asset.write_bytes(payload)
            return json.dumps({"asset": name, "size": len(payload), "sha256": sha, "abi": 1,
                               "owner": relative, "retired": [], "source": declaration.decode()})

        return owner, asset, declaration, payload, build

    def test_dashboard_catalog_release_preserves_manifest_and_rejects_a_resealed_fallback(self):
        stage = PACKAGE["stage_released_public_catalog"]
        verify = PACKAGE["verify_released_public_catalog_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        _, _, _, _, _, _, public = self.public_catalog_build_fixture()
        owner, asset, declaration, payload, build = self.dashboard_catalog_build_fixture()
        stock = owner.read_bytes()
        with self.assertRaisesRegex(SystemExit, "selected release DEB"):
            stage(*args, dashboard=True)
        self.apply()
        with mock.patch.dict(stage.__globals__, run=public):
            stage(*args)
        with mock.patch.dict(stage.__globals__, run=build):
            stage(*args, dashboard=True)
            with self.assertRaisesRegex(SystemExit, "no prebuilt catalog"):
                stage(*args, dashboard=True)
        self.assertEqual(owner.read_bytes(), declaration)
        self.assertTrue(declaration.endswith(stock[stock.index(b"function getToolSurfaceManifest() {"):]))
        self.assertNotIn(b"displayName: definition.name", declaration)
        verify(self.stage, declaration, payload, dashboard=True)
        asset.write_bytes(payload + b"x")
        with self.assertRaisesRegex(SystemExit, "changed its sealed"):
            verify(self.stage, declaration, payload, dashboard=True)
        asset.write_bytes(payload)
        # A receipt alone cannot authorize a second owner or a fallback in a catch.
        changed = declaration.replace(b"  } catch {\n    throw unavailable();", b"  } catch {\n    return [];")
        self.assertNotEqual(changed, declaration)
        owner.write_bytes(changed)
        receipt = json.loads(self.runtime.read_bytes())
        row = next(entry for entry in receipt["files"] if entry["path"] == PACKAGE["DASHBOARD_CATALOG_MODULE"])
        row.update(bytes=len(changed), sha256=hashlib.sha256(changed).hexdigest())
        self.runtime.write_text(json.dumps(receipt))
        with self.assertRaisesRegex(SystemExit, "sole sealed Rust metadata reader"):
            verify(self.stage, changed, payload, dashboard=True)

    def test_public_catalog_release_retires_projection_only_after_the_sealed_build(self):
        stage = PACKAGE["stage_released_public_catalog"]
        verify = PACKAGE["verify_released_public_catalog_payload"]
        owner, compactor, asset, declaration, payload, stock_compactor, build = self.public_catalog_build_fixture()
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        with mock.patch.dict(stage.__globals__, run=mock.Mock(side_effect=build)) as globals_:
            with self.assertRaisesRegex(SystemExit, "selected release DEB"):
                stage(*args)
            globals_["run"].assert_not_called()
        self.apply()
        with mock.patch.dict(stage.__globals__, run=mock.Mock(side_effect=build)) as globals_:
            stage(*args)
            with self.assertRaisesRegex(SystemExit, "no prebuilt catalog"):
                stage(*args)
            globals_["run"].assert_called_once()
        verify(self.stage, declaration, payload)
        self.assertEqual(owner.read_bytes(), declaration)
        self.assertFalse(compactor.exists())
        self.assertEqual((self.stage / "unrelated.txt").read_bytes(), b"unchanged")
        compactor.write_bytes(stock_compactor)
        with self.assertRaisesRegex(SystemExit, "retained the stock catalog"):
            verify(self.stage, declaration, payload)
        compactor.unlink()
        asset.write_bytes(payload + b"x")
        with self.assertRaisesRegex(SystemExit, "changed its sealed public tool catalog"):
            verify(self.stage, declaration, payload)
        asset.write_bytes(payload)
        owner.write_bytes((ROOT / PACKAGE["PUBLIC_CATALOG_MODULE"]).read_bytes())
        with self.assertRaisesRegex(SystemExit, "changed its sealed public tool catalog"):
            verify(self.stage, declaration, payload)

    def system_git_probe_build_fixture(self):
        exe = self.stage / PACKAGE["SYSTEM_GIT_PROBE_BINARY"]
        manifest = self.stage / PACKAGE["SYSTEM_GIT_PROBE_RECEIPT"]
        data = b"\x7fELF\x02\x01\x01" + b"x" * 57
        receipt = {"schemaVersion": 1, "platform": "linux", "arch": "x64", "binary": "relai-git-system-probe",
                   "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}

        def build(*argv):
            self.assertEqual(argv, ("node", ROOT / "scripts/build-system-git-probe.mjs", "--output-root", str(self.stage)))
            exe.parent.mkdir(parents=True)
            exe.write_bytes(data)
            exe.chmod(0o755)
            manifest.write_text(json.dumps(receipt) + "\n")
            return json.dumps(receipt)

        return exe, manifest, receipt, build

    def test_debian_fixed_system_git_replaces_only_the_stock_version_owner(self):
        self.apply()
        exe, manifest, receipt, build = self.system_git_probe_build_fixture()
        stage = PACKAGE["stage_released_system_git_version"]
        verify = PACKAGE["verify_released_system_git_version_payload"]
        with mock.patch.dict(stage.__globals__, run=build):
            stage(self.stage, self.resource_root, self.binary, self.owner_receipt)
        selected = (self.stage / PACKAGE["SYSTEM_GIT_VERSION_MODULE"]).read_bytes()
        self.assertEqual(selected, PACKAGE["DEB_SYSTEM_GIT_VERSION"])
        self.assertEqual(verify(self.stage, exe.read_bytes(), manifest.read_bytes()), receipt)
        callers = PACKAGE["released_deb_system_git_version_callers"]()
        self.assertEqual(set(callers), {"src/core/diagnostics.ts", "src/http/types.ts"})
        for relative, declared in callers.items():
            caller = self.stage / relative
            stock = (ROOT / relative).read_bytes()
            self.assertIn(b"probeDesktopSystemGitVersion", stock)
            self.assertNotIn(b"probeDesktopSystemGitVersion", declared)
            self.assertEqual(caller.read_bytes(), declared)
            syntax = (
                "import { readFileSync } from 'node:fs';"
                "import { stripTypeScriptTypes } from 'node:module';"
                "import { SourceTextModule } from 'node:vm';"
                "new SourceTextModule(stripTypeScriptTypes(readFileSync(process.argv[1],'utf8')));"
            )
            subprocess.run(["node", "--no-warnings", "--experimental-vm-modules", "--input-type=module",
                            "--eval", syntax, str(caller)], check=True, timeout=5)
            trusted = self.runtime.read_bytes()
            # A complete reseal of the stock optional injection is still not
            # the selected diagnostics caller, even if the helper is intact.
            runtime = json.loads(trusted)
            row = next(row for row in runtime["files"] if row["path"] == relative)
            row.update(bytes=len(stock), sha256=hashlib.sha256(stock).hexdigest())
            self.runtime.write_text(json.dumps(runtime))
            caller.write_bytes(stock)
            with self.assertRaisesRegex(SystemExit, "retained Electron Git version injection"):
                verify(self.stage)
            caller.write_bytes(declared)
            self.runtime.write_bytes(trusted)
        diagnostics = callers[PACKAGE["SYSTEM_GIT_VERSION_DIAGNOSTICS"]]
        self.assertIn(b"async () => (await execFileAsync(git, ['--version'], options)).stdout.trim());", diagnostics)
        self.assertIn(b"['-C', workspacePath, 'rev-parse', '--is-inside-work-tree']", diagnostics)
        self.assertNotIn(b"desktopRuntimeCheckCaches", diagnostics)
        legacy = PACKAGE["ELECTRON_GIT_VERSION_BRIDGE"]
        adapter = self.stage / PACKAGE["SYSTEM_GIT_VERSION_ADAPTER"]
        self.assertFalse((self.stage / legacy).exists())
        self.assertEqual(adapter.read_bytes(), (ROOT / legacy).read_bytes())
        self.assertNotIn(legacy, {row["path"] for row in json.loads(self.runtime.read_bytes())["files"]})
        (self.stage / legacy).write_bytes(adapter.read_bytes())
        with self.assertRaisesRegex(SystemExit, "retired Electron Git version bridge"):
            verify(self.stage)
        (self.stage / legacy).unlink()

        # A fixed-path native loss cannot call the old owner. A different
        # configured Git executable still invokes the same stock callback.
        module = selected.decode().replace(
            "import { createDesktopGitVersionProbe } from './systemGitVersionProbe.js';",
            "const createDesktopGitVersionProbe = () => async () => { throw Error('native-fixture-unavailable'); };")
        check = (
            "import assert from 'node:assert/strict';\n" + module +
            "let fallback = 0; const configured = async () => { fallback += 1; return 'configured'; };\n"
            "await assert.rejects(diagnosticsGitVersion('/usr/bin/git', configured), /native-fixture-unavailable/);\n"
            "assert.equal(fallback, 0);\n"
            "assert.equal(await diagnosticsGitVersion('/opt/configured/git', configured), 'configured');\n"
            "assert.equal(fallback, 1);\n"
        )
        subprocess.run(["node", "--input-type=module", "--eval", check], check=True, timeout=5)
        exe.write_bytes(exe.read_bytes() + b"changed")
        with self.assertRaisesRegex(SystemExit, "differs from its service inventory"):
            verify(self.stage)

    def seed_mutation_health(self):
        owner_name = PACKAGE["MUTATION_HEALTH_MODULE"]
        asset_name = PACKAGE["MUTATION_HEALTH_WASM"]
        owner, asset = self.stage / owner_name, self.stage / asset_name
        old = (ROOT / owner_name).read_bytes()
        payload = b"\0asm\1\0\0\0\0\1\0"
        sha = hashlib.sha256(payload).hexdigest()
        generator = (ROOT / "scripts/packaged-mutation-health.mjs").as_uri()
        declaration = subprocess.check_output(["node", "--input-type=module", "--eval",
            "import {mutationHealthOwnerDeclaration} from " + json.dumps(generator)
            + ";process.stdout.write(mutationHealthOwnerDeclaration(process.argv[1],'linux-x64-deb'));", sha])
        self.receipt = json.loads(self.runtime.read_bytes())
        for relative, data in ((owner_name, old), (asset_name, payload),
                               (PACKAGE["MUTATION_HEALTH_LOADER"], (ROOT / PACKAGE["MUTATION_HEALTH_LOADER"]).read_bytes())):
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                                          "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

        def verifier(*command, abi=2):
            self.assertEqual(command[:3], ("node", "--input-type=module", "--eval"))
            self.assertEqual(command[-1], str(asset))
            self.assertIn("verifyDiagnosticsPresentationWasm(readFileSync(process.argv[1]))", command[-2])
            return json.dumps({"assetPath": asset_name, "size": len(payload), "sha256": sha,
                               "abiVersion": abi, "owner": owner_name, "declaration": declaration.decode()})

        return owner, asset, old, declaration, payload, verifier

    def test_mutation_health_cutover_reseals_only_its_checked_projection(self):
        self.apply()
        owner, asset, old, declaration, payload, verifier = self.seed_mutation_health()
        stage = PACKAGE["stage_released_mutation_health"]
        verify = PACKAGE["verify_released_mutation_health_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt)
        before = json.loads(self.runtime.read_bytes())
        with mock.patch.dict(stage.__globals__, run=lambda *argv: verifier(*argv, abi=1)):
            with self.assertRaisesRegex(SystemExit, "exact staged Diagnostics ABI 2"):
                stage(*args)
        self.assertEqual(owner.read_bytes(), old)
        with mock.patch.dict(stage.__globals__, run=verifier):
            stage(*args)
        self.assertEqual(owner.read_bytes(), declaration)
        self.assertEqual(asset.read_bytes(), payload)
        after = json.loads(self.runtime.read_bytes())
        # Exactly one existing inventory member changes; no newly generated
        # asset, alternate selector, or direct Doctor command is staged here.
        before["files"] = [row for row in before["files"] if row["path"] != PACKAGE["MUTATION_HEALTH_MODULE"]]
        after["files"] = [row for row in after["files"] if row["path"] != PACKAGE["MUTATION_HEALTH_MODULE"]]
        self.assertEqual(after, before)
        self.assertEqual(verify(self.stage, declaration, payload), hashlib.sha256(payload).hexdigest())
        owner.write_bytes(old)
        with self.assertRaisesRegex(SystemExit, "differs from its inventory"):
            verify(self.stage, declaration, payload)
        owner.write_bytes(declaration)
        asset.write_bytes(payload + b"x")
        with self.assertRaisesRegex(SystemExit, "differs from its inventory"):
            verify(self.stage, declaration, payload)
        asset.write_bytes(payload)
        (asset.parent / "second.wasm").write_bytes(payload)
        with self.assertRaisesRegex(SystemExit, "sole digest-pinned"):
            verify(self.stage, declaration, payload)

    def test_debian_release_restores_single_native_local_setup_owner(self):
        self.apply()
        relative = PACKAGE["LOCAL_SETUP_HTTP_ENTRY"]
        cli = self.stage / relative
        selected_modules = PACKAGE["released_deb_local_setup_modules"]()
        removed = ("src/localSetup.js", "src/localSetupOwner.js", "src/mcp/installedPlainLocalSetup.js")
        self.assertEqual({item for item, payload in selected_modules.items() if payload is None}, set(removed))
        stock = cli.read_bytes()
        selected = selected_modules[relative]
        self.assertEqual(selected.count(b"--no-profile-write"), stock.count(b"--no-profile-write"))
        for surviving in (b"startStandaloneHttpServer", b"--allow-no-auth", b"registerHttpCliShutdownSignals",
                          b"parent-control", b"closeStandaloneWorkTransport"):
            self.assertEqual(selected.count(surviving), stock.count(surviving))
        for retired in PACKAGE["LOCAL_SETUP_MARKERS"]:
            self.assertNotIn(retired, selected)

        replace = PACKAGE["apply_release_action_modules"]
        before = self.runtime.read_bytes()
        with self.assertRaisesRegex(SystemExit, "regular staged action module"):
            replace(self.stage, self.resource_root, self.binary, self.owner_receipt,
                    {**selected_modules, relative: selected + b"// unrelated edit\n"})
        self.assertEqual(self.runtime.read_bytes(), before)
        self.assertEqual(cli.read_bytes(), stock)
        for owner in removed:
            self.assertEqual((self.stage / owner).read_bytes(), (ROOT / owner).read_bytes())

        verify = PACKAGE["verify_released_local_setup_payload"]
        replace(self.stage, self.resource_root, self.binary, self.owner_receipt, selected_modules)
        clean = self.runtime.read_bytes()
        original_rows = {row["path"]: row for row in json.loads(before)["files"]}
        final_rows = {row["path"]: row for row in json.loads(clean)["files"]}
        self.assertEqual(set(original_rows) - set(final_rows), set(removed))
        shared = "src/localSetupClaim.js"
        self.assertEqual(final_rows[shared], original_rows[shared])
        self.assertEqual((self.stage / shared).read_bytes(), (ROOT / shared).read_bytes())
        self.assertEqual(verify(self.stage), hashlib.sha256(selected).hexdigest())
        for owner in (*removed, "src/localSetup.runtime.js"):
            with self.subTest(owner=owner):
                initializer = self.stage / owner
                self.assertFalse(os.path.lexists(initializer))
                initializer.write_bytes(b"retired fixture")
                with self.assertRaisesRegex(SystemExit, "retains a Node bootstrap owner"):
                    verify(self.stage)
                initializer.unlink()
                rows = json.loads(clean)
                rows["files"].append({"path": owner, "bytes": 1, "sha256": "0" * 64, "executable": False})
                self.runtime.write_text(json.dumps(rows))
                with self.assertRaisesRegex(SystemExit, "retains a Node bootstrap owner"):
                    verify(self.stage)
                self.runtime.write_bytes(clean)

    def test_debian_doctor_pruning_preserves_the_dashboard_and_stock_cli(self):
        relative = PACKAGE["DOCTOR_PRODUCT_UX"]
        module = self.stage / relative
        stock = (ROOT / relative).read_bytes()
        selected = PACKAGE["released_deb_product_ux"]()
        before = self.runtime.read_bytes()
        self.assertEqual(module.read_bytes(), stock)
        self.assertLess(len(selected), len(stock))
        for name in (b"doctorFix", b"healthMonitorIndependent", b"workspaceMutationSafetySummaryIndependent",
                     b"existingDirectoryPath", b"git add --renormalize"):
            self.assertIn(name, stock)
            self.assertNotIn(name, selected)
        for name in (b"dashboardData", b"liveLogTail", b"healthMonitorLive", b"buildHealthMonitor",
                     b"cautionSummary", b"setupWizard", b"stateExport", b"stateImport"):
            definition = rb"(?ms)^function " + name + rb"\(.*?^\}\n"
            self.assertEqual(re.findall(definition, selected), re.findall(definition, stock))
            self.assertEqual(len(re.findall(definition, selected)), 1)
        syntax = subprocess.run(["node", "--input-type=module", "--check"], input=selected,
                                capture_output=True, check=False, timeout=5)
        self.assertEqual(syntax.returncode, 0, syntax.stderr)
        replace = PACKAGE["apply_release_action_modules"]
        with self.assertRaisesRegex(SystemExit, "exact stock Doctor-only bodies"):
            replace(self.stage, self.resource_root, self.binary, self.owner_receipt,
                    {relative: selected.replace(b"healthMonitorLive", b"otherHealthMonitor")})
        self.assertEqual(self.runtime.read_bytes(), before)
        self.assertEqual(module.read_bytes(), stock)
        replace(self.stage, self.resource_root, self.binary, self.owner_receipt, {relative: selected})
        verify = PACKAGE["verify_released_doctor_product_ux"]
        self.assertEqual(verify(self.stage), hashlib.sha256(selected).hexdigest())
        module.write_bytes(stock)
        with self.assertRaisesRegex(SystemExit, "retained the npm Doctor CLI"):
            verify(self.stage)
        module.write_bytes(selected)
        cli = self.stage / PACKAGE["NODE_DOCTOR_CLI"]
        cli.write_bytes((ROOT / PACKAGE["NODE_DOCTOR_CLI"]).read_bytes())
        with self.assertRaisesRegex(SystemExit, "retained the npm Doctor CLI"):
            verify(self.stage)
        cli.unlink()
        clean = self.runtime.read_bytes()
        receipt = json.loads(clean)
        receipt["files"].append({"path": PACKAGE["NODE_DOCTOR_CLI"], "bytes": 1,
                                 "sha256": "0" * 64, "executable": False})
        self.runtime.write_text(json.dumps(receipt))
        with self.assertRaisesRegex(SystemExit, "retained the npm Doctor CLI"):
            verify(self.stage)
        self.runtime.write_bytes(clean)
        self.assertEqual(verify(self.stage), hashlib.sha256(selected).hexdigest())
        self.assertEqual((ROOT / relative).read_bytes(), stock)

    def test_debian_release_retires_only_the_marked_connector_writer_and_electron_http_entry(self):
        self.apply()
        selected = PACKAGE["released_deb_connector_publish_modules"]()
        replace = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_connector_publish_payload"]
        old = {relative: (self.stage / relative).read_bytes() for relative in selected}
        receipt = self.runtime.read_bytes()
        retained_names = (b"readLaunchEnv", b"readConnectionProfile", b"buildConnectionSummary")
        http = PACKAGE["DEB_HTTP_SERVER"]
        publication_only = {relative: re.sub(
            rb"(?ms)^ *// relai-package: legacy-connection-publish begin\n"
            rb".*?^ *// relai-package: legacy-connection-publish end\n", b"", payload)
            for relative, payload in old.items()}
        for relative, payload in selected.items():
            expected = publication_only[relative]
            if relative == http:
                expected, cuts = re.subn(
                    rb"(?ms)^function startHttpServer\([^\n]+\n.*?^\}\n\n", b"", expected)
                self.assertEqual(cuts, 1)
                expected = expected.replace(b", startHttpServer,", b",", 1)
                self.assertNotRegex(payload, rb"\bstartHttpServer\b")
                self.assertIn(b"return createHttpServer(options,true);", payload)
                self.assertIn(b"export { resolveHttpRequestTimeoutMs, startStandaloneHttpServer };", payload)
                cli = (ROOT / PACKAGE["LOCAL_SETUP_HTTP_ENTRY"]).read_bytes()
                self.assertIn(b"await import('../src/httpServer.ts')", cli)
                self.assertIn(b"server = startStandaloneHttpServer(", cli)
            self.assertEqual(payload, expected)
            for name in retained_names:
                if relative == "src/connectionProfile.js":
                    self.assertIn(b"function " + name + b"(", payload)
                    exports = re.search(rb"(?m)^export \{[^}]+\};$", payload)
                    self.assertIsNotNone(exports)
                    self.assertIn(name, exports.group())
                else:
                    call = b"connection." + name + b"("
                    self.assertEqual(payload.count(call), 1)
            self.assertNotIn(b"writeConnectionProfile", payload)
        bad = {**selected, "src/httpServer.ts": selected["src/httpServer.ts"] + b"// unrelated edit\n"}
        with self.assertRaisesRegex(SystemExit, "exact stock publication blocks"):
            replace(self.stage, self.resource_root, self.binary, self.owner_receipt, bad)
        self.assertEqual(self.runtime.read_bytes(), receipt)
        for relative, payload in old.items():
            self.assertEqual((self.stage / relative).read_bytes(), payload)

        replace(self.stage, self.resource_root, self.binary, self.owner_receipt, selected)
        self.assertEqual(verify(self.stage), {path: hashlib.sha256(data).hexdigest() for path, data in selected.items()})
        # Parse extracted TypeScript as ESM even without package.json.
        server = self.stage / http
        esm = self.root / "selected-standalone-http.mts"
        esm.write_bytes(server.read_bytes())
        syntax = subprocess.run(["node", "--check", esm], capture_output=True, text=True,
                                check=False, timeout=5)
        self.assertEqual(syntax.returncode, 0, syntax.stderr)

        # Even with a matching receipt, a complete legacy Electron entry
        # cannot be restored independently of the retired publisher.
        selected_receipt = self.runtime.read_bytes()
        server.write_bytes(publication_only[http])
        changed = json.loads(selected_receipt)
        http_row = next(row for row in changed["files"] if row["path"] == http)
        http_row.update(bytes=len(publication_only[http]), sha256=hashlib.sha256(publication_only[http]).hexdigest())
        self.runtime.write_text(json.dumps(changed))
        with self.assertRaisesRegex(SystemExit, "retained a Node connector publisher or Electron HTTP entry"):
            verify(self.stage)
        server.write_bytes(selected[http])
        self.runtime.write_bytes(selected_receipt)
        profile = self.stage / "src/connectionProfile.js"
        profile.write_bytes(old["src/connectionProfile.js"])
        with self.assertRaisesRegex(SystemExit, "retained a Node connector publisher"):
            verify(self.stage)

    def test_debian_release_removes_only_legacy_node_stdio_ownership(self):
        self.apply()
        selected = PACKAGE["released_deb_node_stdio_modules"]()
        replace = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_node_stdio_payload"]
        old = {relative: (self.stage / relative).read_bytes() for relative in selected}
        receipt = self.runtime.read_bytes()
        runtime = "src/core/mcp-runtime.ts"
        fallback = "src/mcp/transportFallback.ts"
        self.assertIn(b"export async function startMcpStdio", old[runtime])
        self.assertIn(b"function createFallbackAwareStdioTransport", old[fallback])
        self.assertIn(b"export function createMcpServerForRequest", selected[runtime])
        self.assertIn(b"return handleTransportFallbackRequest", selected[runtime])
        self.assertIn(b"async function handleTransportFallbackRequest", selected[fallback])
        self.assertIn(b"export {", selected[fallback])
        self.assertNotIn(b"@modelcontextprotocol/server/stdio", selected[runtime] + selected[fallback])
        bad = {**selected, fallback: selected[fallback] + b"// unrelated HTTP edit\n"}
        with self.assertRaisesRegex(SystemExit, "exact stock stdio blocks"):
            replace(self.stage, self.resource_root, self.binary, self.owner_receipt, bad)
        self.assertEqual(self.runtime.read_bytes(), receipt)
        for relative, payload in old.items():
            self.assertEqual((self.stage / relative).read_bytes(), payload)
        replace(self.stage, self.resource_root, self.binary, self.owner_receipt, selected)
        verify(self.stage)
        (self.stage / runtime).write_bytes(old[runtime])
        with self.assertRaisesRegex(SystemExit, "retained Node stdio code"):
            verify(self.stage)
        (self.stage / runtime).write_bytes(selected[runtime])
        for relative in PACKAGE["NODE_STDIO_FORBIDDEN"]:
            with self.subTest(restored=relative):
                legacy_entry = self.stage / relative
                legacy_entry.write_bytes(old.get(relative, b"legacy compiled stdio fixture"))
                with self.assertRaisesRegex(SystemExit, "retained a Node stdio entry"):
                    verify(self.stage)
                legacy_entry.unlink()
        verify(self.stage)

    def test_appimage_requires_exact_unsealed_updater_and_one_inventory_row(self):
        relative = PACKAGE["ELECTRON_UPDATER_VERSION_BRIDGE"]
        bridge = self.stage / relative
        stock = bridge.read_bytes()
        row = next(item for item in self.receipt["files"] if item["path"] == relative)
        with mock.patch.dict(STAGE.__globals__, run=mock.Mock()):
            bridge.write_bytes(stock + b"// changed")
            with self.assertRaisesRegex(SystemExit, "unsealed AppImage updater bridge"):
                STAGE(self.stage, self.resource_root, package_role="appimage")
            self.assertEqual(bridge.read_bytes(), stock + b"// changed")
            bridge.write_bytes(stock)
            self.receipt["files"].append(row)
            self.write_runtime()
            before = self.runtime.read_bytes()
            with self.assertRaisesRegex(SystemExit, "differs from its receipt"):
                STAGE(self.stage, self.resource_root, package_role="appimage")
            self.assertEqual(bridge.read_bytes(), stock)
            self.assertEqual(self.runtime.read_bytes(), before)

    def test_same_layout_appimage_keeps_unselected_payload_and_cannot_disable_deb_verification(self):
        self.seed_mutation_health()
        self.seed_history()
        self.seed_diagnostics()
        self.seed_checks()
        self.seed_http_probe()
        self.seed_inspect_readiness()
        self.seed_draft_pr()
        self.seed_push()
        self.seed_commit()
        self.seed_git_admission_owner()
        self.seed_restore()
        self.seed_edit()
        self.seed_automation_status("computer")
        self.seed_computer_displays()
        self.seed_automation_status("browser")
        self.seed_automation_status("browser", "tabsOwner.js")
        self.seed_automation_status("browser", "handoffOwner.js")
        self.seed_automation_status("browser", "navigateOwner.js")
        self.seed_automation_status("browser", "snapshotOwner.js")
        self.seed_automation_status("browser", "resumeOwner.js")
        self.seed_automation_status("browser", "startOwner.js")
        self.seed_automation_status("browser", "downloadOwner.js")
        self.seed_automation_status("browser", "uploadOwner.js")
        self.seed_automation_status("browser", "screenshotOwner.js")
        self.seed_automation_status("browser", "interactOwner.js")
        self.seed_automation_status("computer", "uiStopOwner.js")
        self.seed_automation_status("browser", "openTabOwner.js")
        self.seed_automation_status("browser", "closeTabOwner.js")
        self.seed_automation_status("browser", "stopOwner.js")
        self.seed_snapshot()
        self.seed_process_actions()
        self.seed_search()
        self.seed_replay()
        def inventory():
            return {p.relative_to(self.stage): p.read_bytes() for p in self.stage.rglob("*") if p.is_file()}
        before = inventory()
        self.assertIn(b"--initialize-local", before[Path(PACKAGE["LOCAL_SETUP_HTTP_ENTRY"])])
        self.assertIn(b"--fresh-work-writer", before[Path(PACKAGE["LOCAL_SETUP_HTTP_ENTRY"])])
        for relative in PACKAGE["NODE_LOCAL_SETUP_MODULES"]:
            self.assertEqual(before[Path(relative)], (ROOT / relative).read_bytes())
        for relative in PACKAGE["NODE_CONNECTOR_PUBLISH"]:
            self.assertIn(b"writeConnectionProfile", before[Path(relative)])
        self.assertIn(b"function startHttpServer(", before[Path(PACKAGE["DEB_HTTP_SERVER"])])
        run = mock.Mock()
        with mock.patch.dict(STAGE.__globals__, run=run):
            STAGE(self.stage, PACKAGE["candidate_contract"]()["resource_root"], package_role="deb-candidate")
            self.assertEqual(inventory(), before)
            self.assertEqual([call.args[1] for call in run.call_args_list],
                             [PACKAGE["RESOURCE_STAGE_SCRIPT"], PACKAGE["RESOURCE_VERIFY_SCRIPT"]])
            run.reset_mock()
            for role, binary, seal in (("appimage", self.binary, self.owner_receipt),
                                       ("deb-release", self.binary, None),
                                       ("deb-release", None, self.owner_receipt),
                                       ("deb-release", None, None),
                                       ("deb-candidate", None, None), ("unknown", None, None)):
                with self.subTest(role=role, binary=binary, seal=seal), self.assertRaises(SystemExit):
                    STAGE(self.stage, self.resource_root, package_role=role,
                          canonical_binary=binary, canonical_receipt=seal)
            run.assert_not_called()
            self.binary.write_bytes(b"changed after sealing")
            with self.assertRaises(SystemExit):
                STAGE(self.stage, self.resource_root, package_role="deb-release",
                      canonical_binary=self.binary, canonical_receipt=self.owner_receipt)
            self.assertEqual(inventory(), before)
            run.reset_mock()
            files = STAGE(self.stage, self.resource_root, package_role="appimage")
            self.assertEqual([call.args[1] for call in run.call_args_list],
                             [PACKAGE["RESOURCE_STAGE_SCRIPT"], PACKAGE["RESOURCE_VERIFY_SCRIPT"]])
            relative = "src/bridge/windowsUpdaterVersion.js"
            self.assertNotIn(f"{self.resource_root}/{relative}", files)
            after = inventory()
            self.assertEqual(before.pop(Path(relative)), (ROOT / relative).read_bytes())
            receipt = Path("relai-service-runtime.json")
            expected = json.loads(before.pop(receipt))
            expected["files"] = [row for row in expected["files"] if row["path"] != relative]
            self.assertEqual(json.loads(after.pop(receipt)), expected)
            self.assertEqual(after, before)

    def seed_history(self):
        for relative in (*PACKAGE["history_release_modules"](), *PACKAGE["goal_status_release_modules"](),
                         *PACKAGE["goal_pause_release_modules"](), *PACKAGE["goal_stop_release_modules"](),
                         *PACKAGE["goal_resume_release_modules"](),
                         *PACKAGE["goal_update_release_modules"](),
                         *PACKAGE["result_release_modules"](),
                         *PACKAGE["work_status_release_modules"](), *PACKAGE["work_begin_release_modules"](), *PACKAGE["work_plan_release_modules"](),
                         *PACKAGE["work_context_release_modules"](),
                         *PACKAGE["work_stop_release_modules"](),
                         *PACKAGE["work_finish_release_modules"](),
                         *PACKAGE["work_cancel_release_modules"]()):
            data = (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()

    def test_goal_status_retires_only_its_public_effect(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_goal_status_payload"]
        marker = self.stage / PACKAGE["GOAL_STATUS_MODULE"]
        legacy = self.stage / PACKAGE["GOAL_STATUS_RETIRED"]
        original = legacy.read_bytes()
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt,
                PACKAGE["goal_status_release_modules"]())
        legacy.write_bytes(b"wrong bytes")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(marker.read_bytes(), (ROOT / PACKAGE["GOAL_STATUS_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        apply(*args)
        verify(self.stage)
        rows = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(rows[PACKAGE["GOAL_STATUS_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["GOAL_STATUS_RETIRED"], rows)
        self.assertFalse(os.path.lexists(legacy))
        self.assertEqual((self.stage / PACKAGE["HISTORY_MODULE"]).read_bytes(), (ROOT / PACKAGE["HISTORY_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        with self.assertRaisesRegex(SystemExit, "retained a superseded owner"):
            verify(self.stage)

    def test_goal_pause_retires_only_its_public_effect(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_goal_pause_payload"]
        marker = self.stage / PACKAGE["GOAL_PAUSE_MODULE"]
        legacy = self.stage / PACKAGE["GOAL_PAUSE_RETIRED"]
        original = legacy.read_bytes()
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt,
                PACKAGE["goal_pause_release_modules"]())
        legacy.write_bytes(b"wrong bytes")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(marker.read_bytes(), (ROOT / PACKAGE["GOAL_PAUSE_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        apply(*args)
        verify(self.stage)
        rows = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(rows[PACKAGE["GOAL_PAUSE_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["GOAL_PAUSE_RETIRED"], rows)
        self.assertFalse(os.path.lexists(legacy))
        self.assertEqual((self.stage / PACKAGE["HISTORY_MODULE"]).read_bytes(), (ROOT / PACKAGE["HISTORY_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        with self.assertRaisesRegex(SystemExit, "retained a superseded owner"):
            verify(self.stage)

    def test_goal_stop_retires_only_its_public_effect(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_goal_stop_payload"]
        marker = self.stage / PACKAGE["GOAL_STOP_MODULE"]
        legacy = self.stage / PACKAGE["GOAL_STOP_RETIRED"]
        original = legacy.read_bytes()
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt,
                PACKAGE["goal_stop_release_modules"]())
        legacy.write_bytes(b"wrong bytes")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(marker.read_bytes(), (ROOT / PACKAGE["GOAL_STOP_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        apply(*args)
        verify(self.stage)
        rows = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(rows[PACKAGE["GOAL_STOP_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["GOAL_STOP_RETIRED"], rows)
        self.assertFalse(os.path.lexists(legacy))
        self.assertEqual((self.stage / PACKAGE["HISTORY_MODULE"]).read_bytes(), (ROOT / PACKAGE["HISTORY_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        with self.assertRaisesRegex(SystemExit, "retained a superseded owner"):
            verify(self.stage)

    def test_goal_resume_retires_only_its_public_effect(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_goal_resume_payload"]
        marker = self.stage / PACKAGE["GOAL_RESUME_MODULE"]
        legacy = self.stage / PACKAGE["GOAL_RESUME_RETIRED"]
        original = legacy.read_bytes()
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt,
                PACKAGE["goal_resume_release_modules"]())
        legacy.write_bytes(b"wrong bytes")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(marker.read_bytes(), (ROOT / PACKAGE["GOAL_RESUME_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        apply(*args)
        verify(self.stage)
        rows = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(rows[PACKAGE["GOAL_RESUME_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["GOAL_RESUME_RETIRED"], rows)
        self.assertFalse(os.path.lexists(legacy))
        self.assertEqual((self.stage / PACKAGE["HISTORY_MODULE"]).read_bytes(), (ROOT / PACKAGE["HISTORY_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        with self.assertRaisesRegex(SystemExit, "retained a superseded owner"):
            verify(self.stage)

    def test_goal_update_retires_only_its_public_effect(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_goal_update_payload"]
        marker = self.stage / PACKAGE["GOAL_UPDATE_MODULE"]
        legacy = self.stage / PACKAGE["GOAL_UPDATE_RETIRED"]
        original = legacy.read_bytes()
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt,
                PACKAGE["goal_update_release_modules"]())
        legacy.write_bytes(b"wrong bytes")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(marker.read_bytes(), (ROOT / PACKAGE["GOAL_UPDATE_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        apply(*args)
        verify(self.stage)
        rows = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(rows[PACKAGE["GOAL_UPDATE_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["GOAL_UPDATE_RETIRED"], rows)
        self.assertFalse(os.path.lexists(legacy))
        self.assertEqual((self.stage / PACKAGE["HISTORY_MODULE"]).read_bytes(), (ROOT / PACKAGE["HISTORY_MODULE"]).read_bytes())
        legacy.write_bytes(original)
        with self.assertRaisesRegex(SystemExit, "retained a superseded owner"):
            verify(self.stage)

    def test_work_result_retires_only_its_authenticated_retriever(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_result_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, PACKAGE["result_release_modules"]())
        marker = self.stage / PACKAGE["RESULT_MODULE"]
        target = self.stage / PACKAGE["RESULT_RETIRED"]
        history = self.stage / PACKAGE["HISTORY_MODULE"]
        before = (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        legacy = target.read_bytes()
        target.write_bytes(b"not the original owner")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(before, (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes()))
        target.write_bytes(legacy)
        apply(*args)
        verify(self.stage)
        receipt = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(receipt[PACKAGE["RESULT_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["RESULT_RETIRED"], receipt)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(history.read_bytes(), before[1])
        target.write_bytes(legacy)
        with self.assertRaises(SystemExit):
            verify(self.stage)
        target.unlink()
        marker.write_bytes(before[0])
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_work_status_retires_only_its_authenticated_observer(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_work_status_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, PACKAGE["work_status_release_modules"]())
        marker = self.stage / PACKAGE["WORK_STATUS_MODULE"]
        target = self.stage / PACKAGE["WORK_STATUS_RETIRED"]
        adapter = self.stage / PACKAGE["WORK_STATUS_ADAPTER"]
        history = self.stage / PACKAGE["HISTORY_MODULE"]
        original = adapter.read_bytes()
        before = (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        legacy = target.read_bytes()
        target.write_bytes(b"not the original owner")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(before, (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes()))
        target.write_bytes(legacy)
        adapter.write_bytes(original + b"\n// changed shared helper")
        with self.assertRaisesRegex(SystemExit, "staged action module differs from its source"):
            apply(*args)
        self.assertEqual(before, (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes()))
        self.assertEqual(target.read_bytes(), legacy)
        adapter.write_bytes(original)
        apply(*args)
        verify(self.stage)
        selected = adapter.read_bytes()
        self.assertRegex(selected, rb"function withPinnedRetainedSource\b")
        self.assertIn(b"'./contracts/mcp.ts'", selected)
        self.assertNotIn(b"./contracts/mcp.runtime.js", selected)
        self.assertNotRegex(selected, rb"\b(?:nativeWorkSummaryAvailable|projectNativeWorkSummary|workSummary)\b")
        self.assertIn(b"bindReplayProjection", original)
        self.assertNotRegex(selected, rb"legacyNativeReplay|bindReplayProjection|projectNativeReplay")
        # The finite Process List tripwire still uses these same private
        # availability/capacity rules. Do not remove that shared custody.
        for declaration in (b"function nativeReplayAvailable(", b"function listLegacyProcesses("):
            stock = original.split(declaration, 1)[1].split(b"\n}", 1)[0]
            retained = selected.split(declaration, 1)[1].split(b"\n}", 1)[0]
            self.assertEqual(stock, retained)
        self.assertIn(b"import { legacyProcessList } from './bridge/legacyProcessList.js';", selected)
        receipt = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(receipt[PACKAGE["WORK_STATUS_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertEqual(receipt[PACKAGE["WORK_STATUS_ADAPTER"]],
                         {"path": PACKAGE["WORK_STATUS_ADAPTER"], "bytes": len(selected),
                          "sha256": hashlib.sha256(selected).hexdigest(), "executable": False})
        self.assertNotIn(PACKAGE["WORK_STATUS_RETIRED"], receipt)
        adapter.write_bytes(original)
        with self.assertRaisesRegex(SystemExit, "exact shared helper without legacy Work Summary"):
            verify(self.stage)
        adapter.write_bytes(selected)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(history.read_bytes(), before[1])
        target.write_bytes(legacy)
        with self.assertRaises(SystemExit):
            verify(self.stage)
        target.unlink()
        marker.write_bytes(before[0])
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_work_begin_retires_only_its_authenticated_begin_owner(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_work_begin_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, PACKAGE["work_begin_release_modules"]())
        marker = self.stage / PACKAGE["WORK_BEGIN_MODULE"]
        target = self.stage / PACKAGE["WORK_BEGIN_RETIRED"]
        history = self.stage / PACKAGE["HISTORY_MODULE"]
        before = (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        legacy = target.read_bytes()
        target.write_bytes(b"not the original owner")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(before, (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes()))
        target.write_bytes(legacy)
        apply(*args)
        verify(self.stage)
        receipt = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(receipt[PACKAGE["WORK_BEGIN_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["WORK_BEGIN_RETIRED"], receipt)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(history.read_bytes(), before[1])
        target.write_bytes(legacy)
        with self.assertRaises(SystemExit):
            verify(self.stage)
        target.unlink()
        marker.write_bytes(before[0])
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_work_plan_retires_only_its_authenticated_plan_owner(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_work_plan_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, PACKAGE["work_plan_release_modules"]())
        marker = self.stage / PACKAGE["WORK_PLAN_MODULE"]
        target = self.stage / PACKAGE["WORK_PLAN_RETIRED"]
        history = self.stage / PACKAGE["HISTORY_MODULE"]
        before = (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        legacy = target.read_bytes()
        target.write_bytes(b"not the original owner")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(before, (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes()))
        target.write_bytes(legacy)
        apply(*args)
        verify(self.stage)
        receipt = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(receipt[PACKAGE["WORK_PLAN_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["WORK_PLAN_RETIRED"], receipt)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(history.read_bytes(), before[1])
        target.write_bytes(legacy)
        with self.assertRaises(SystemExit):
            verify(self.stage)
        target.unlink()
        marker.write_bytes(before[0])
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_work_context_retires_only_its_authenticated_context_owner(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_work_context_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, PACKAGE["work_context_release_modules"]())
        marker = self.stage / PACKAGE["WORK_CONTEXT_MODULE"]
        target = self.stage / PACKAGE["WORK_CONTEXT_RETIRED"]
        history = self.stage / PACKAGE["HISTORY_MODULE"]
        before = (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        legacy = target.read_bytes()
        target.write_bytes(b"not the original owner")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(before, (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes()))
        target.write_bytes(legacy)
        apply(*args)
        verify(self.stage)
        receipt = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(receipt[PACKAGE["WORK_CONTEXT_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["WORK_CONTEXT_RETIRED"], receipt)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(history.read_bytes(), before[1])
        target.write_bytes(legacy)
        with self.assertRaises(SystemExit):
            verify(self.stage)
        target.unlink()
        marker.write_bytes(before[0])
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_work_stop_retires_only_its_authenticated_stop_owner(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_work_stop_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, PACKAGE["work_stop_release_modules"]())
        marker = self.stage / PACKAGE["WORK_STOP_MODULE"]
        target = self.stage / PACKAGE["WORK_STOP_RETIRED"]
        history = self.stage / PACKAGE["HISTORY_MODULE"]
        before = (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        legacy = target.read_bytes()
        target.write_bytes(b"not the original owner")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(before, (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes()))
        target.write_bytes(legacy)
        apply(*args)
        verify(self.stage)
        receipt = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(receipt[PACKAGE["WORK_STOP_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["WORK_STOP_RETIRED"], receipt)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(history.read_bytes(), before[1])
        target.write_bytes(legacy)
        with self.assertRaises(SystemExit):
            verify(self.stage)
        target.unlink()
        marker.write_bytes(before[0])
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_work_cancel_retires_only_its_authenticated_cancel_owner(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_work_cancel_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, PACKAGE["work_cancel_release_modules"]())
        marker = self.stage / PACKAGE["WORK_CANCEL_MODULE"]
        target = self.stage / PACKAGE["WORK_CANCEL_RETIRED"]
        history = self.stage / PACKAGE["HISTORY_MODULE"]
        before = (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        legacy = target.read_bytes()
        target.write_bytes(b"not the original owner")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(before, (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes()))
        target.write_bytes(legacy)
        apply(*args)
        verify(self.stage)
        receipt = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(receipt[PACKAGE["WORK_CANCEL_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["WORK_CANCEL_RETIRED"], receipt)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(history.read_bytes(), before[1])
        target.write_bytes(legacy)
        with self.assertRaises(SystemExit):
            verify(self.stage)
        target.unlink()
        marker.write_bytes(before[0])
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_work_finish_retires_only_its_authenticated_finish_owner(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_work_finish_payload"]
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, PACKAGE["work_finish_release_modules"]())
        marker = self.stage / PACKAGE["WORK_FINISH_MODULE"]
        target = self.stage / PACKAGE["WORK_FINISH_RETIRED"]
        history = self.stage / PACKAGE["HISTORY_MODULE"]
        before = (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes())
        with self.assertRaises(SystemExit):
            verify(self.stage)
        legacy = target.read_bytes()
        target.write_bytes(b"not the original owner")
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(before, (marker.read_bytes(), history.read_bytes(), self.runtime.read_bytes()))
        target.write_bytes(legacy)
        apply(*args)
        verify(self.stage)
        receipt = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(receipt[PACKAGE["WORK_FINISH_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        self.assertNotIn(PACKAGE["WORK_FINISH_RETIRED"], receipt)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(history.read_bytes(), before[1])
        target.write_bytes(legacy)
        with self.assertRaises(SystemExit):
            verify(self.stage)
        target.unlink()
        marker.write_bytes(before[0])
        with self.assertRaises(SystemExit):
            verify(self.stage)

    def test_work_history_retires_only_the_selected_action(self):
        self.seed_history()
        apply = PACKAGE["apply_release_action_modules"]
        verify = PACKAGE["verify_released_history_payload"]
        changes = PACKAGE["history_release_modules"]()
        marker = self.stage / PACKAGE["HISTORY_MODULE"]
        target = self.stage / PACKAGE["HISTORY_RETIRED"][-1]
        original = target.read_bytes()
        target.write_bytes(b"wrong bytes")
        args = (self.stage, self.resource_root, self.binary, self.owner_receipt, changes)
        with self.assertRaises(SystemExit):
            apply(*args)
        self.assertEqual(marker.read_bytes(), (ROOT / PACKAGE["HISTORY_MODULE"]).read_bytes())
        target.write_bytes(original)
        apply(*args)
        verify(self.stage)
        receipt = {item["path"]: item for item in json.loads(self.runtime.read_bytes())["files"]}
        self.assertEqual(receipt[PACKAGE["HISTORY_MODULE"]]["sha256"], hashlib.sha256(marker.read_bytes()).hexdigest())
        for name in PACKAGE["HISTORY_RETIRED"]:
            self.assertNotIn(name, receipt)
            self.assertFalse(os.path.lexists(self.stage / name))
        target.write_bytes(original)
        with self.assertRaisesRegex(SystemExit, "retained a superseded owner"):
            verify(self.stage)

    def seed_computer_displays(self):
        paths = {}
        for relative in ("src/computer/displaysOwner.js", "src/computer/batchOwner.js"):
            data = (ROOT / relative).read_bytes()
            file = self.stage / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
            paths[relative] = (file, data)
        for relative in ("src/mcp/installedComputerDisplays.js", "src/mcp/installedRustActions.ts"):
            data = (ROOT / relative).read_bytes()
            target = self.stage / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            self.receipt["files"].append({"path": relative, "bytes": len(data),
                "sha256": hashlib.sha256(data).hexdigest(), "executable": False})
        self.write_runtime()
        return paths

    def test_computer_displays_and_batch_replace_only_the_public_registrations(self):
        paths = self.seed_computer_displays()
        modules = PACKAGE["computer_displays_release_modules"]()
        self.assertEqual(set(modules), set(paths))
        PACKAGE["apply_release_action_modules"](self.stage, self.resource_root, self.binary, self.owner_receipt, modules)
        verify = PACKAGE["verify_released_computer_displays_payload"]
        verify(self.stage)
        for action in ("Displays", "Batch"):
            file, data = paths[f"src/computer/{action.lower()}Owner.js"]
            selected = f"export {{ computer{action} }} from '../mcp/installedComputer{action}.js';\n".encode()
            self.assertEqual(file.read_bytes(), selected)
            self.assertNotIn(b"adapter.listDisplays", file.read_bytes())
            self.assertNotIn(b"batch does not support nested", file.read_bytes())
            file.write_bytes(data)
            with self.assertRaises(SystemExit):
                verify(self.stage)
            file.write_bytes(selected)
        for relative, retired in (
            ("src/mcp/installedComputerDisplays.js", b"await runReadOnlyProcess('/usr/bin/xrandr', ['--current']);"),
            ("src/mcp/installedRustActions.ts", b"const oldFrame = 'computerDisplaysRequest';"),
        ):
            with self.subTest(relative=relative):
                file = self.stage / relative
                original = file.read_bytes()
                file.write_bytes(original + b"\n" + retired)
                with self.assertRaisesRegex(SystemExit, "superseded Node probe"):
                    verify(self.stage)
                file.write_bytes(original)
        verify(self.stage)

    def test_pipeline_keeps_verifier_after_explicit_declaration(self):
        self.seed_windows_only_helpers()
        self.seed_history()
        self.seed_diagnostics()
        self.seed_checks()
        self.seed_compose()
        self.seed_http_probe()
        self.seed_inspect_readiness()
        self.seed_draft_pr()
        self.seed_push()
        self.seed_commit()
        self.seed_git_admission_owner()
        self.seed_restore()
        self.seed_edit()
        self.seed_automation_status("computer")
        self.seed_computer_displays()
        self.seed_automation_status("browser")
        self.seed_automation_status("browser", "tabsOwner.js")
        self.seed_automation_status("browser", "handoffOwner.js")
        self.seed_automation_status("browser", "navigateOwner.js")
        self.seed_automation_status("browser", "snapshotOwner.js")
        self.seed_automation_status("browser", "resumeOwner.js")
        self.seed_automation_status("browser", "startOwner.js")
        self.seed_automation_status("browser", "downloadOwner.js")
        self.seed_automation_status("browser", "uploadOwner.js")
        self.seed_automation_status("browser", "screenshotOwner.js")
        self.seed_automation_status("browser", "interactOwner.js")
        self.seed_automation_status("computer", "uiStopOwner.js")
        self.seed_automation_status("browser", "openTabOwner.js")
        self.seed_automation_status("browser", "closeTabOwner.js")
        self.seed_automation_status("browser", "stopOwner.js")
        self.seed_snapshot()
        self.seed_process_actions()
        self.seed_search()
        self.seed_replay()
        queue_owner, queue_asset, _, queue_declaration, queue_payload, queue_build = self.seed_workspace_queue()
        health_owner, health_asset, _, health_declaration, health_payload, health_verify = self.seed_mutation_health()
        git_binary, git_manifest, git_receipt, git_build = self.system_git_probe_build_fixture()
        bearer_owner, bearer_asset, _, bearer_declaration, bearer_payload, bearer_build = self.local_bearer_build_fixture()
        catalog_owner, compactor, catalog_asset, catalog_declaration, catalog_payload, _, catalog_build = self.public_catalog_build_fixture()
        _, _, dashboard_declaration, dashboard_payload, dashboard_build = self.dashboard_catalog_build_fixture()
        events = []
        previous = STAGE.__globals__["run"]

        def observe_run(*argv):
            if argv[1] == ROOT / "scripts/build-system-git-probe.mjs":
                return git_build(*argv)
            if argv[1] == "--input-type=module":
                if "buildWorkspaceQueueWasm({outputRoot:process.argv[1]})" in argv[3]:
                    return queue_build(*argv)
                if "verifyDiagnosticsPresentationWasm" in argv[3]:
                    return health_verify(*argv)
                if "stageConfiguredLocalBearer" in argv[3]:
                    return bearer_build(*argv)
                if "stagePublicToolCatalog" in argv[3]:
                    self.assertEqual((self.stage / PACKAGE["SEARCH_MODULE"]).read_bytes(),
                                     PACKAGE["selected_search_modules"]()[PACKAGE["SEARCH_MODULE"]])
                    return catalog_build(*argv)
                if "stageDashboardToolCatalog" in argv[3]:
                    return dashboard_build(*argv)
                return previous(*argv)  # Read only the shared build-time constants.
            events.append(str(argv[1]))
            expected = UNSELECTED if len(events) == 1 else SELECTED
            self.assertEqual(self.module.read_bytes(), expected)
            if len(events) == 1:
                self.assertEqual(argv, ("node", PACKAGE["RESOURCE_STAGE_SCRIPT"], "--destination", self.stage,
                                        "--platform", "linux", "--arch", "x64",
                                        "--dependency-profile", "deb-release-native-git"))
                self.seed_git_dependency_projection()
                self.seed_deb_build_identity()
            else:
                self.assertEqual(queue_owner.read_bytes(), queue_declaration)
                self.assertEqual(queue_asset.read_bytes(), queue_payload)
                self.assertEqual(health_owner.read_bytes(), health_declaration)
                self.assertEqual(health_asset.read_bytes(), health_payload)
                PACKAGE["verify_released_local_setup_payload"](self.stage)
                PACKAGE["verify_released_doctor_product_ux"](self.stage)
                PACKAGE["verify_released_connector_publish_payload"](self.stage)
                PACKAGE["verify_released_node_stdio_payload"](self.stage)
                self.assertEqual(PACKAGE["verify_released_system_git_version_payload"](
                    self.stage, git_binary.read_bytes(), git_manifest.read_bytes()), git_receipt)
                self.assertEqual(bearer_owner.read_bytes(), bearer_declaration)
                self.assertEqual(bearer_asset.read_bytes(), bearer_payload)
                self.assertEqual(catalog_owner.read_bytes(), catalog_declaration)
                self.assertEqual(catalog_asset.read_bytes(), catalog_payload)
                self.assertFalse(compactor.exists())
            return ""

        STAGE.__globals__["run"] = observe_run
        try:
            files = STAGE(self.stage, self.resource_root, package_role="deb-release",
                          canonical_binary=self.binary, canonical_receipt=self.owner_receipt)
        finally:
            STAGE.__globals__["run"] = previous
        self.assertEqual(events, [str(PACKAGE["RESOURCE_STAGE_SCRIPT"]), str(PACKAGE["RESOURCE_VERIFY_SCRIPT"])])
        self.assertIn(self.resource_root + "/" + MODULE, files)
        self.assertIn(self.resource_root + "/relai-service-runtime.json", files)
        self.assertIn(self.resource_root + "/" + PACKAGE["WORKSPACE_QUEUE_ARTIFACT"], files)
        PACKAGE["verify_released_workspace_queue_payload"](self.stage, queue_declaration, queue_payload)
        PACKAGE["verify_released_mutation_health_payload"](self.stage, health_declaration, health_payload)
        PACKAGE["verify_released_local_setup_payload"](self.stage)
        PACKAGE["verify_released_doctor_product_ux"](self.stage)
        PACKAGE["verify_released_connector_publish_payload"](self.stage)
        PACKAGE["verify_released_node_stdio_payload"](self.stage)
        for relative in PACKAGE["NODE_LOCAL_SETUP_MODULES"]:
            self.assertNotIn(self.resource_root + "/" + relative, files)
        self.assertIn(self.resource_root + "/src/localSetupClaim.js", files)
        self.assertIn(self.resource_root + "/" + PACKAGE["LOCAL_BEARER_WASM"], files)
        PACKAGE["verify_released_local_bearer_payload"](self.stage, bearer_payload)
        self.assertIn(self.resource_root + "/" + PACKAGE["PUBLIC_CATALOG_WASM"], files)
        PACKAGE["verify_released_public_catalog_payload"](self.stage, catalog_declaration, catalog_payload)
        self.assertIn(self.resource_root + "/" + PACKAGE["DASHBOARD_CATALOG_WASM"], files)
        PACKAGE["verify_released_public_catalog_payload"](self.stage, dashboard_declaration, dashboard_payload, dashboard=True)
        PACKAGE["verify_released_read_payload"](self.stage)
        PACKAGE["verify_released_snapshot_payload"](self.stage)
        PACKAGE["verify_released_process_payload"](self.stage)
        PACKAGE["verify_released_checks_payload"](self.stage)
        PACKAGE["verify_released_http_probe_payload"](self.stage)
        PACKAGE["verify_released_draft_pr_payload"](self.stage)
        PACKAGE["verify_released_push_payload"](self.stage)
        PACKAGE["verify_released_commit_payload"](self.stage)
        PACKAGE["verify_released_restore_payload"](self.stage)
        PACKAGE["verify_released_ui_stop_payload"](self.stage)
        PACKAGE["verify_released_browser_status_payload"](self.stage)
        PACKAGE["verify_released_browser_tabs_payload"](self.stage)
        PACKAGE["verify_released_browser_open_tab_payload"](self.stage)
        PACKAGE["verify_released_browser_stop_payload"](self.stage)
        PACKAGE["verify_released_browser_close_tab_payload"](self.stage)
        PACKAGE["verify_released_browser_handoff_payload"](self.stage)
        PACKAGE["verify_released_browser_navigate_payload"](self.stage)
        PACKAGE["verify_released_browser_snapshot_payload"](self.stage)
        PACKAGE["verify_released_browser_resume_payload"](self.stage)
        PACKAGE["verify_released_browser_download_payload"](self.stage)
        PACKAGE["verify_released_browser_screenshot_payload"](self.stage)
        PACKAGE["verify_released_browser_interact_payload"](self.stage)
        PACKAGE["verify_released_computer_status_payload"](self.stage)
        PACKAGE["verify_released_computer_displays_payload"](self.stage)
        PACKAGE["verify_released_inspect_readiness_payload"](self.stage)
        PACKAGE["verify_released_diagnostics_payload"](self.stage)
        PACKAGE["verify_released_search_payload"](self.stage)
        PACKAGE["verify_released_replay_payload"](self.stage)
        PACKAGE["verify_released_goal_status_payload"](self.stage)
        PACKAGE["verify_released_goal_pause_payload"](self.stage)
        PACKAGE["verify_released_goal_stop_payload"](self.stage)
        PACKAGE["verify_released_goal_resume_payload"](self.stage)
        PACKAGE["verify_released_goal_update_payload"](self.stage)
        PACKAGE["verify_released_result_payload"](self.stage)
        PACKAGE["verify_released_work_status_payload"](self.stage)
        work_summary_path = PACKAGE["WORK_STATUS_ADAPTER"]
        self.assertEqual(files[f"{self.resource_root}/{work_summary_path}"], self.stage / work_summary_path)
        self.assertNotIn(f"{self.resource_root}/{PACKAGE['WORK_STATUS_RETIRED']}", files)
        PACKAGE["verify_released_work_begin_payload"](self.stage)
        PACKAGE["verify_released_work_plan_payload"](self.stage)
        PACKAGE["verify_released_work_context_payload"](self.stage)
        skill_path = PACKAGE["SKILL_DISCOVERY"]
        self.assertNotIn(f"{self.resource_root}/{skill_path}", files)
        self.assertNotIn(skill_path, {entry["path"] for entry in json.loads(self.runtime.read_bytes())["files"]})
        verify_skills = PACKAGE["verify_released_skill_discovery_payload"]
        verify_skills(self.stage)
        restored = self.stage / skill_path
        restored.write_bytes((ROOT / skill_path).read_bytes())
        with self.assertRaisesRegex(SystemExit, "retired Node skill discovery"):
            verify_skills(self.stage)
        restored.unlink()
        PACKAGE["verify_released_work_stop_payload"](self.stage)
        PACKAGE["verify_released_work_cancel_payload"](self.stage)
        PACKAGE["verify_released_compose_payload"](self.stage)
        for retired in (*PACKAGE["ELECTRON_DESKTOP_BRIDGES"], *PACKAGE["DEB_WINDOWS_COMPUTER_HELPERS"],
                        *PACKAGE["DEB_WINDOWS_JOB_INPUTS"]):
            self.assertNotIn(f"{self.resource_root}/{retired}", files)
        PACKAGE["verify_released_desktop_bridges_absent"](self.stage)
        PACKAGE["verify_released_dashboard_bootstrap_payload"](self.stage)
        PACKAGE["verify_released_browser_driver_payload"](self.stage)
        PACKAGE["verify_released_windows_uia_payload"](self.stage)
        PACKAGE["verify_released_work_finish_payload"](self.stage)

    def test_cli_rejects_obsolete_candidate_owner_override(self):
        result = subprocess.run([sys.executable, "-B", str(PACKAGER), "--installed-read-owner", "rust",
                                 "absent-desktop", "absent-mcp", str(self.root / "absent.deb")],
                                capture_output=True, text=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unrecognized arguments: --installed-read-owner", result.stderr)
        self.assertFalse((self.root / "absent.deb").exists())


class DebReadDispatch(unittest.TestCase):
    def test_tidy_plan_exact_node_stat_date(self):
        # Node 26 non-bigint stat.mtime.toISOString(), including the two
        # consecutive nanoseconds straddling a binary64 half millisecond.
        for ns, expected in (
            (-1_500_001, "1969-12-31T23:59:59.998Z"),
            (-1_500_000, "1969-12-31T23:59:59.999Z"),
            (-500_001, "1969-12-31T23:59:59.999Z"),
            (-500_000, "1970-01-01T00:00:00.000Z"),
            (-1, "1970-01-01T00:00:00.000Z"),
            (0, "1970-01-01T00:00:00.000Z"),
            (499_999, "1970-01-01T00:00:00.000Z"),
            (500_000, "1970-01-01T00:00:00.001Z"),
            (999_500_000, "1970-01-01T00:00:01.000Z"),
            (1_797_144_895_372_499_877, "2026-12-13T06:54:55.372Z"),
            (1_797_144_895_372_499_878, "2026-12-13T06:54:55.373Z"),
            (1_797_144_895_372_500_000, "2026-12-13T06:54:55.373Z"),
            (1_797_144_895_999_500_000, "2026-12-13T06:54:56.000Z"),
        ):
            with self.subTest(ns=ns):
                self.assertEqual(SMOKE["tidy_stat_date"](ns), expected)

    def setUp(self):
        # Keep the original Read-only controls independent of the additional
        # selected routes; exercise their exact merged sequence below.
        self.interact_actions = dict(SMOKE["ADDITIONAL_ACTION_PROBES"])
        self.screenshot_actions = dict(self.interact_actions)
        self.assertEqual([self.screenshot_actions.pop(i) for i in (766, 767, 727)],
                         ["relai_browser:interact"] * 2 + ["relai_browser:tabs"])
        self.batch_upload_actions = dict(self.screenshot_actions)
        self.assertEqual([self.batch_upload_actions.pop(i) for i in (690, 691)], ["relai_browser:screenshot"] * 2)
        self.assertTrue({696, 697, 698, 699, 709, 723, 726, 727, 766, 767, 768, 769, 778, 779}
                        .isdisjoint(self.screenshot_actions))
        self.batch_actions = dict(self.batch_upload_actions)
        self.assertEqual(self.batch_actions.pop(760), "relai_browser:upload")
        self.download_actions = dict(self.batch_actions)
        self.assertEqual(self.download_actions.pop(780), "relai_computer:batch")
        self.start_download_upload_actions = {**self.download_actions, 760: "relai_browser:upload"}
        self.start_actions = dict(self.download_actions)
        self.assertEqual(self.start_actions.pop(770), "relai_browser:download")
        self.assertTrue({709, 778, 779}.isdisjoint(self.download_actions))
        self.joined_resume_stop_actions = dict(self.start_actions)
        self.assertEqual([self.joined_resume_stop_actions.pop(i) for i in (700, 701, 644, 703)],
                         ["relai_browser:start"] * 3 + ["relai_browser:stop"])
        self.start_and_upload_actions = {**self.start_actions, 760: "relai_browser:upload"}
        self.upload_actions = {**self.joined_resume_stop_actions, 760: "relai_browser:upload"}
        self.assertTrue({709, 766, 767, 768, 769, 778, 779}.isdisjoint(self.start_download_upload_actions))
        self.resume_actions = dict(self.joined_resume_stop_actions)
        self.assertEqual(self.resume_actions.pop(646), "relai_browser:stop")
        self.stop_actions = dict(self.joined_resume_stop_actions)
        self.assertEqual(self.stop_actions.pop(677), "relai_browser:resume")
        self.joined_browser_actions = dict(self.resume_actions)
        self.assertEqual(self.joined_browser_actions.pop(677), "relai_browser:resume")
        self.assertTrue({647, 648, 678, 679, 681, 683}.isdisjoint(self.joined_resume_stop_actions))
        self.browser_snapshot_actions = dict(self.joined_browser_actions)
        self.assertEqual([self.browser_snapshot_actions.pop(i) for i in (645, 654)],
                         ["relai_browser:open_tab"] * 2)
        self.open_tab_actions = dict(self.joined_browser_actions)
        self.assertEqual([self.open_tab_actions.pop(i) for i in (710, 711)],
                         ["relai_browser:snapshot"] * 2)
        self.combined_actions = dict(self.browser_snapshot_actions)
        self.assertEqual([self.combined_actions.pop(i) for i in (710, 711)], ["relai_browser:snapshot"] * 2)
        self.assertTrue({666, 667, 718, 719}.isdisjoint(self.joined_browser_actions))
        self.all_browser_actions = dict(self.combined_actions)
        self.assertEqual(self.all_browser_actions.pop(720), "relai_browser:handoff")
        self.close_tab_actions = dict(self.all_browser_actions)
        self.assertEqual(self.close_tab_actions.pop(680), "relai_browser:navigate")
        self.network_and_navigate_actions = dict(self.all_browser_actions)
        self.assertEqual(self.network_and_navigate_actions.pop(668), "relai_browser:close_tab")
        self.network_actions = dict(self.close_tab_actions)
        self.assertEqual(self.network_actions.pop(668), "relai_browser:close_tab")
        self.handoff_actions = dict(self.combined_actions)
        self.assertEqual([self.handoff_actions.pop(i) for i in (630, 631, 668, 680)],
                         ["relai_ui:network"] * 2 + ["relai_browser:close_tab", "relai_browser:navigate"])
        self.assertTrue({638, 639, 669, 670, 688, 689, 721, 722, 724}.isdisjoint(self.combined_actions))
        self.grouped_actions = dict(self.network_actions)
        self.assertEqual([self.grouped_actions.pop(i) for i in (630, 631)], ["relai_ui:network"] * 2)
        self.assertTrue({638, 639, 721, 722, 724}.isdisjoint(self.combined_actions))
        self.push_actions = dict(self.grouped_actions)
        self.assertEqual([self.push_actions.pop(i) for i in (660, 661)], ["relai_computer:displays"] * 2)
        self.complete_actions = dict(self.push_actions)
        self.assertEqual(self.complete_actions.pop(490), "relai_publish:push")
        self.actions = dict(self.complete_actions)
        # Exercise the pre-Tabs matrix unchanged first; the full test then
        # inserts the one real, ordered Tabs row and uses the actual gate.
        self.assertEqual(self.actions.pop(640), "relai_browser:tabs")
        self.assertEqual(self.actions.get(26), "relai_exec:default")
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_process:write"], [230, 231])
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_process:start"], [73])
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_process:stop"], [360, 361])
        self.assertEqual(self.actions[232], "relai_process:read")
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_changes:replay"], [60, 61])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_changes:checkpoint"], [64, 66])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_changes:diff"], [130, 131, 132, 133])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_publish:draft_pr"], [330, 331])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_publish:commit"], [480, 481])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_edit:default"], [162, 485])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_changes:restore"], [460, 461])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_changes:tidy_run"], [470, 471])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_changes:tidy_plan"], [160, 161])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_browser:status"], [340, 341])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_ui:stop"], [520])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_ui:start"], [521])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_ui:viewport"], [550])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_ui:interact"], [620])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_ui:console"], [632, 633])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_ui:snapshot"], [570])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_ui:reload"], [580])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_ui:screenshot"], [590])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_ui:navigate"], [600])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_computer:status"], [200, 201])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_computer:stop"], [510])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_computer:approve_app"], [530])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_computer:revoke_app"], [536])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:diagnostics"], [180])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:symbol"], [220])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:definition"], [290])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:impact"], [380])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:implementation"], [310])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:trace"], [370])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:related"], [390])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:architecture"], [420])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:audit"], [410])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:hover"], [260])
        self.assertEqual([key for key, name in self.actions.items() if name == "relai_inspect:references"], [270, 274])
        patch = mock.patch.dict(SMOKE["verify_read_dispatches"].__globals__, ADDITIONAL_ACTION_PROBES={})
        patch.start()
        self.addCleanup(patch.stop)
        self.requests = [(request, "resources/read" if request == 16 else "tools/call", 50000 + request)
                         for request in (13, 27, 14, 15, 16, 23, 32)]
        self.lines = [f"RELAI_DEB_READ_DISPATCH={pid} {method} 00000000-0000-4000-8000-{request:012d}\n".encode()
                      for request, method, pid in self.requests]
        self.add_compose_observations(self.requests, self.lines)
        self.end = b"RELAI_DEB_READ_DISPATCH=end\n"

    @staticmethod
    def add_compose_observations(rows, lines):
        for i, (number, method, pid) in enumerate(rows):
            if number in (14, 52):
                outer = 30000 + number
                rows[i] = (number, method, (outer, pid))
                lines[i] += f"RELAI_DEB_COMPOSE_DISPATCH={outer} {method} 00000000-0000-4000-8000-{number + 1000:012d}\n".encode()

    def test_push_worktree_unit_only_for_the_authenticated_positive_probe(self):
        uses_unit = SMOKE["push_uses_worktree_unit"]
        params = {"name": "relai_publish", "arguments": {"action": "push"}}
        allowed = {"canonical": True, "admitted": True, "refusal": None}
        self.assertTrue(uses_unit(490, "tools/call", params, **allowed))
        for probe, change in ((496, {"admitted": False}), (497, {"refusal": "push"}), (489, {})):
            self.assertFalse(uses_unit(probe, "tools/call", params, **{**allowed, "canonical": False, **change}))
        for change in ({"canonical": False}, {"admitted": False}, {"refusal": "push"}):
            with self.assertRaisesRegex(RuntimeError, "Push worktree witness assignment"):
                uses_unit(490, "tools/call", params, **{**allowed, **change})
        for method, candidate in (("resources/read", params), ("tools/call", {"name": "relai_publish"}),
                                  ("tools/call", {"name": "relai_exec", "arguments": {"action": "push"}}),
                                  ("tools/call", {"name": "relai_publish", "arguments": {"action": "commit"}}),
                                  ("tools/call", {"name": "relai_publish", "arguments": {"action": "push", "branch": "main"}})):
            with self.assertRaisesRegex(RuntimeError, "Push worktree witness assignment"):
                uses_unit(490, method, candidate, **allowed)

    def test_commit_worktree_unit_binds_exact_authenticated_dry_and_inferred_probes(self):
        uses_unit = SMOKE["commit_uses_worktree_unit"]
        dry = {"name": "relai_publish", "arguments": {"action": "commit", "dryRun": True}}
        actual = {"name": "relai_publish", "arguments": {"message": "fixture"}}
        allowed = {"canonical": True, "admitted": True, "refusal": None}
        self.assertTrue(uses_unit(480, "tools/call", dry, **allowed))
        self.assertTrue(uses_unit(481, "tools/call", actual, **allowed))
        for probe in (485, 488, 489, 490):
            self.assertFalse(uses_unit(probe, "tools/call", actual, **{**allowed, "canonical": False}))
        for change in ({"canonical": False}, {"admitted": False}, {"refusal": "commit"}):
            with self.assertRaisesRegex(RuntimeError, "Commit worktree witness assignment"):
                uses_unit(480, "tools/call", dry, **{**allowed, **change})
        for probe, method, params in ((480, "tools/call", actual), (481, "tools/call", dry),
                                      (480, "resources/read", dry), (481, "tools/call", {"name": "relai_exec"})):
            with self.assertRaisesRegex(RuntimeError, "Commit worktree witness assignment"):
                uses_unit(probe, method, params, **allowed)

    def test_draft_worktree_unit_binds_exact_authenticated_independent_and_inferred_probes(self):
        uses_unit = SMOKE["draft_uses_worktree_unit"]
        independent = {"name": "relai_publish", "arguments": {
            "workspace": SMOKE["PROJECT_ALIAS"], "action": "draft_pr", "base": "HEAD~1", "head": "HEAD",
        }}
        inferred = {"name": "relai_publish", "arguments": {
            "work_id": "fixture", "base": "HEAD~1", "title": "  Local draft  ", "body": "  Local text only.  ",
        }}
        allowed = {"canonical": True, "admitted": True, "refusal": None}
        self.assertTrue(uses_unit(330, "tools/call", independent, **allowed))
        self.assertTrue(uses_unit(331, "tools/call", inferred, **allowed))
        for probe in (338, 339, 480, 490):
            self.assertFalse(uses_unit(probe, "tools/call", inferred, **{**allowed, "canonical": False}))
        for change in ({"canonical": False}, {"admitted": False}, {"refusal": "draft-pr"}):
            with self.assertRaisesRegex(RuntimeError, "Draft PR worktree witness assignment"):
                uses_unit(330, "tools/call", independent, **{**allowed, **change})
        for probe, method, params in ((331, "tools/call", independent), (330, "tools/call", inferred),
                                      (330, "resources/read", independent), (331, "tools/call", {"name": "relai_exec"}),
                                      (331, "tools/call", {**inferred, "arguments": {**inferred["arguments"], "work_id": ""}})):
            with self.assertRaisesRegex(RuntimeError, "Draft PR worktree witness assignment"):
                uses_unit(probe, method, params, **allowed)

    def test_unified_edit_worktree_unit_binds_the_exact_edit_not_the_publish_id(self):
        uses_unit = SMOKE["unified_edit_uses_worktree_unit"]
        request = {"name": "relai_edit", "arguments": {
            "workspace": SMOKE["PROJECT_ALIAS"], "work_id": "fixture",
            "updateText": SMOKE["COMMIT_FIXTURE_UNIFIED_PATCH"], "runChecks": False, "returnDiff": False,
        }}
        allowed = {"canonical": True, "admitted": True, "refusal": None}
        self.assertTrue(uses_unit(485, "tools/call", request, **allowed))
        for probe in (162, 480, 486, 487, 490):
            self.assertFalse(uses_unit(probe, "tools/call", request, **allowed))
        for change in ({"canonical": False}, {"admitted": False}, {"refusal": "edit"}):
            with self.assertRaisesRegex(RuntimeError, "unified Edit worktree witness assignment"):
                uses_unit(485, "tools/call", request, **{**allowed, **change})
        for change in ({"updateText": "*** Begin Patch"}, {"runChecks": True}, {"work_id": ""}, {"path": "other.txt"}):
            with self.assertRaisesRegex(RuntimeError, "unified Edit worktree witness assignment"):
                uses_unit(485, "tools/call", {**request, "arguments": {**request["arguments"], **change}}, **allowed)

    def test_push_unit_witness_rejects_missing_wrong_extra_or_public_pid(self):
        check = SMOKE["require_action_unit_witness"]
        public = {(71, 99): True}
        pinned = {(pid, pid + 28): True for pid in range(72, 80)}
        check(public, pinned, True, "Push unit witness", unit_count=8)
        for units in ({}, {(72, 100): True}, {key: True for key in pinned if key != (74, 102)},
                      {**pinned, (80, 108): True}, {**pinned, (72, 100): False},
                      {key: True for key in pinned if key != (72, 100)} | {(71, 100): True}):
            with self.assertRaisesRegex(RuntimeError, "Push unit witness"):
                check(public, units, True, "Push unit witness", unit_count=8)
        check({}, {}, False, "Push unit witness")
        with self.assertRaisesRegex(RuntimeError, "Push unit witness"):
            check({}, {(72, 100): True}, False, "Push unit witness")

    def test_unified_edit_requires_three_distinct_pinned_guests(self):
        check = SMOKE["require_action_unit_witness"]
        public = {(71, 99): True}
        exact = {(72, 100): True, (73, 101): True, (74, 102): True}
        check(public, exact, True, "Edit unit witness", unit_count=3)
        for units in ({}, {(72, 100): True}, {**exact, (75, 103): True},
                      {**exact, (74, 102): False}, {(72, 100): True, (72, 101): True, (74, 102): True},
                      {(71, 100): True, (73, 101): True, (74, 102): True}):
            with self.assertRaisesRegex(RuntimeError, "Edit unit witness"):
                check(public, units, True, "Edit unit witness", unit_count=3)

    def test_validation_unit_observer_distinguishes_implicit_diagnostics_and_http(self):
        uses_unit = SMOKE["validation_uses_check_unit"]

        def validation(**args):
            return {"name": "relai_validate", "arguments": args}

        # #98 unauthenticated, #99 withheld and #91 Work omit action.
        for args in ({"workspace": "app", "command": "fixture", "timeoutMs": 11000},
                     {"work_id": "fixture", "command": "fixture"}, {"commands": ["fixture"]},
                     {"maxResults": 1}, {"action": "diagnostics"}, {"action": "checks"},
                     {"check": "fixture"}, {"workspace": "app"}):
            self.assertTrue(uses_unit(validation(**args)), args)
        for args in ({"route": "/health"}, {"action": "http", "route": "/health"},
                     {"action": "  ", "route": "/health"}, {"action": "unknown"},
                     {"action": []}, {"route": 1}):
            self.assertFalse(uses_unit(validation(**args)), args)
        for params in (None, {}, {"name": "relai_validate"}, {"name": "relai_validate", "arguments": None},
                       {"name": "relai_inspect", "arguments": {"action": "diagnostics"}}):
            self.assertFalse(uses_unit(params), params)

    def test_exec_and_inspect_grace_require_the_observed_child_and_host_fd_to_drain(self):
        wait = SMOKE["wait_action_release"]
        parent = (12, 30)
        pin = mock.Mock(st_dev=7, st_ino=42)
        for pid, owner_fd in ((101, b"/proc/37/fd/4"), (102, b"/proc/37/fd/9")):
            clock, files, identify = mock.Mock(), mock.Mock(), mock.Mock()
            with mock.patch.dict(wait.__globals__, time=clock, os=files, process_identity=identify):
                # Running, reaped but not forwarded, then host descriptor released.
                clock.monotonic.side_effect = [1, 2, 3]
                identify.side_effect = [parent, (37, 41), parent, FileNotFoundError(), parent, ProcessLookupError()]
                files.stat.side_effect = [pin, FileNotFoundError()]
                wait(37, parent, pin, (pid, 41), owner_fd, 5)
                self.assertEqual(identify.call_args_list, [mock.call(37), mock.call(pid)] * 3)
                self.assertEqual(files.stat.call_args_list, [mock.call(owner_fd)] * 2)
                # Early child exit alone cannot admit the next observer.
                clock.monotonic.side_effect = [1, 5]
                identify.side_effect = [parent, FileNotFoundError()]
                files.stat.side_effect = [pin]
                with self.assertRaises(RuntimeError):
                    wait(37, parent, pin, (pid, 41), owner_fd, 5)
                for rows in ([parent, (37, 99)], [(12, 99)]):
                    clock.monotonic.side_effect = [1]
                    identify.side_effect = rows
                    with self.assertRaises(RuntimeError):
                        wait(37, parent, pin, (pid, 41), owner_fd, 5)
                for other_fd in (b"/proc/12/fd/4", b"/proc/37/fd/../4", b"/some/file"):
                    with self.assertRaises(RuntimeError):
                        wait(37, parent, pin, (pid, 41), other_fd, 5)

    def test_commit_setup_requires_its_own_exact_work_edit(self):
        check = SMOKE["require_work_edit"]
        target = Path("commit-owned.txt")
        body = {"ok": True, "workspace": SMOKE["PROJECT_ALIAS"], "work_id": "active", "path": target.name,
                "plannerPath": "write", "mutationEffect": "applied", "changedFiles": [target.name]}
        check(body, "active", target)
        for bad in ({"ok": False}, {"workspace": "other"}, {"work_id": "other"}, {"path": "other"},
                    {"plannerPath": "other"}, {"mutationEffect": "none"}, {"changedFiles": []},
                    {"changedFiles": [target.name, "other"]}, {"content": "private"}):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                check({**body, **bad}, "active", target)

    def test_other_routes_require_their_own_trace_and_never_satisfy_read(self):
        verify = SMOKE["verify_read_dispatches"]
        parse = SMOKE["private_read_dispatches"]
        for actions in ({26: "relai_exec:default", 40: "relai_snapshot:default", 50: "relai_search:text"},
                        {key: value for key, value in self.actions.items() if key != 104}, self.actions):
            pending = 104 in actions
            numbers = [13, *([26] if 26 in actions else []), 27, *([100] if 100 in actions else []), 14, 15, 16,
                       *([64, 66] if 64 in actions else []), *([130, 131, 132, 133] if 130 in actions else []),
                       *([160] if 160 in actions else []), *([162] if 162 in actions else []), *([161] if 161 in actions else []), *([470, 471] if 470 in actions else []),
                       *([330, 331] if 330 in actions else []),
                       *([460, 461] if 460 in actions else []), *([485] if 485 in actions else []),
                       *([480, 481] if 480 in actions else []),
                       *([240] if 240 in actions else []),
                       *([170, 171] if 170 in actions else []),
                       *([17, 140] if 17 in actions else []),
                       23, *([31] if 31 in actions else []), 32,
                       *sorted(set(actions) - {26, 64, 66, 17, 31, 100, 140, 130, 131, 132, 133, 160, 162, 161, 470, 471, 330, 331, 460, 461, 485, 480, 481, 170, 171,
                                               240, 241, 242, 243, 280, 281, 300, 301, 303})]
            if pending:
                numbers.remove(104)
                numbers.insert(numbers.index(74), 104)
            if 74 in actions:
                self.assertEqual(numbers[numbers.index(73):numbers.index(74) + 1],
                                 [73, 104, 74] if pending else [73, 74])
            if 230 in actions:
                for number in (230, 231, 232, 360, 361):
                    numbers.remove(number)
                live = numbers.index(74) + 1
                numbers[live:live] = [230, 231, 232, 360, 361]
            if 240 in actions:
                numbers.insert(numbers.index(110), 241)
                numbers.insert(numbers.index(190) + 1, 242)
                numbers.insert(numbers.index(191) + 1, 243)
                numbers.insert(numbers.index(110) + 1, 280)
                numbers.insert(numbers.index(111) + 1, 281)
                numbers.insert(numbers.index(280) + 1, 300)
                numbers.insert(numbers.index(281) + 1, 301)
                numbers.insert(numbers.index(301) + 1, 303)
            if 521 in actions:
                numbers.remove(521)
                numbers.insert(numbers.index(520), 521)
            if 550 in actions:
                numbers.remove(550)
                numbers.insert(numbers.index(520), 550)
            if 620 in actions:
                numbers.remove(620)
                numbers.insert(numbers.index(520), 620)
            if 570 in actions:
                numbers.remove(570)
                numbers.insert(numbers.index(520), 570)
            if 580 in actions:
                numbers.remove(580)
                numbers.insert(numbers.index(520), 580)
            if 590 in actions:
                numbers.remove(590)
                numbers.insert(numbers.index(520), 590)
            if 600 in actions:
                numbers.remove(600)
                numbers.insert(numbers.index(520), 600)
            for number in (632, 633):
                if number in actions:
                    numbers.remove(number)
                    numbers.insert(numbers.index(520), number)
            if 12 in actions:
                # Physical order of original Begin calls, not sorted IDs.
                for issuer, next_call in ((12, 13), (112, 240), (30, 31), (114, 241), (302, 303),
                                          (192, 190), (194, 191), (322, 320), (350, 351), (352, 353)):
                    numbers.remove(issuer)
                    numbers.insert(numbers.index(next_call), issuer)
            rows = [(number, "resources/read" if number == 16 else "tools/call", 2147483647 - number)
                    for number in numbers]
            lines = []
            for number, method, pid in rows:
                label = actions.get(number, "relai_read:default").split(":")[0].removeprefix("relai_").upper()
                if actions.get(number) == "relai_process:list":
                    label = "PROCESS_LIST"
                if actions.get(number) == "relai_process:read":
                    label = "PROCESS_READ"
                if actions.get(number) == "relai_process:write":
                    label = "PROCESS_WRITE"
                if actions.get(number) == "relai_process:start":
                    label = "PROCESS_START"
                if actions.get(number) == "relai_process:stop":
                    label = "PROCESS_STOP"
                if actions.get(number) == "relai_changes:replay":
                    label = "REPLAY"
                if actions.get(number) == "relai_changes:checkpoint":
                    label = "CHECKPOINT"
                if actions.get(number) == "relai_changes:diff":
                    label = "DIFF"
                if actions.get(number) == "relai_publish:commit":
                    label = "COMMIT"
                if actions.get(number) == "relai_edit:default":
                    label = "EDIT"
                if actions.get(number) == "relai_changes:restore":
                    label = "RESTORE"
                if actions.get(number) == "relai_publish:draft_pr":
                    label = "DRAFT_PR"
                if actions.get(number) == "relai_changes:tidy_run":
                    label = "TIDY_RUN"
                if actions.get(number) == "relai_changes:tidy_plan":
                    label = "TIDY_PLAN"
                if actions.get(number) == "relai_work:history":
                    label = "HISTORY"
                if actions.get(number) == "relai_work:goal_status":
                    label = "GOAL_STATUS"
                if actions.get(number) == "relai_work:goal_pause":
                    label = "GOAL_PAUSE"
                if actions.get(number) == "relai_work:goal_stop":
                    label = "GOAL_STOP"
                if actions.get(number) == "relai_work:goal_resume":
                    label = "GOAL_RESUME"
                if actions.get(number) == "relai_work:goal_update":
                    label = "GOAL_UPDATE"
                if actions.get(number) == "relai_validate:http":
                    label = "VALIDATE_HTTP"
                if actions.get(number) == "relai_browser:status":
                    label = "BROWSER_STATUS"
                if actions.get(number) == "relai_ui:start":
                    label = "UI_START"
                if actions.get(number) == "relai_ui:viewport":
                    label = "UI_VIEWPORT"
                if actions.get(number) == "relai_ui:snapshot":
                    label = "UI_SNAPSHOT"
                if actions.get(number) == "relai_ui:reload":
                    label = "UI_RELOAD"
                if actions.get(number) == "relai_ui:screenshot":
                    label = "UI_SCREENSHOT"
                if actions.get(number) == "relai_ui:interact":
                    label = "UI_INTERACT"
                if actions.get(number) == "relai_ui:console":
                    label = "UI_CONSOLE"
                if actions.get(number) == "relai_ui:navigate":
                    label = "UI_NAVIGATE"
                if actions.get(number) == "relai_ui:stop":
                    label = "UI_STOP"
                if actions.get(number) == "relai_computer:status":
                    label = "COMPUTER_STATUS"
                if actions.get(number) == "relai_computer:stop":
                    label = "COMPUTER_STOP"
                if actions.get(number) == "relai_computer:approve_app":
                    label = "COMPUTER_APPROVE_APP"
                if actions.get(number) == "relai_computer:revoke_app":
                    label = "COMPUTER_REVOKE_APP"
                if actions.get(number) == "relai_inspect:hover":
                    label = "INSPECT_HOVER"
                if actions.get(number) == "relai_inspect:references":
                    label = "INSPECT_REFERENCES"
                if actions.get(number) == "relai_inspect:symbol":
                    label = "INSPECT_SYMBOL"
                if actions.get(number) == "relai_inspect:definition":
                    label = "INSPECT_DEFINITION"
                if actions.get(number) == "relai_inspect:impact":
                    label = "INSPECT_IMPACT"
                if actions.get(number) == "relai_inspect:implementation":
                    label = "INSPECT_IMPLEMENTATION"
                if actions.get(number) == "relai_inspect:trace":
                    label = "INSPECT_TRACE"
                if actions.get(number) == "relai_inspect:related":
                    label = "INSPECT_RELATED"
                if actions.get(number) == "relai_inspect:architecture":
                    label = "INSPECT_ARCHITECTURE"
                if actions.get(number) == "relai_search:semantic":
                    label = "SEARCH_SEMANTIC"
                if actions.get(number) == "relai_inspect:audit":
                    label = "INSPECT_AUDIT"
                if actions.get(number) == "relai_inspect:diagnostics":
                    label = "INSPECT_DIAGNOSTICS"
                if actions.get(number) == "relai_validate:checks":
                    label = "CHECKS"
                if actions.get(number) == "relai_validate:diagnostics":
                    label = "DIAGNOSTICS"
                if actions.get(number) == "relai_work:result":
                    label = "RESULT"
                if actions.get(number) == "relai_work:cancel":
                    label = "WORK_CANCEL"
                if actions.get(number) == "relai_work:stop":
                    label = "WORK_STOP"
                if actions.get(number) == "relai_work:finish":
                    label = "WORK_FINISH"
                if actions.get(number) == "relai_work:complete":
                    label = "WORK_COMPLETE"
                if actions.get(number) == "relai_work:context":
                    label = "CONTEXT"
                if actions.get(number) == "relai_work:begin":
                    label = "BEGIN"
                if actions.get(number) == "relai_work:plan":
                    label = "PLAN"
                if actions.get(number) == "relai_work:status":
                    label = "STATUS"
                lines.append(f"RELAI_DEB_{label}_DISPATCH={pid} {method} 00000000-0000-4000-8000-{number:012d}\n".encode())
            self.add_compose_observations(rows, lines)
            groups = [parse(line + self.end) for line in lines]

            def ordered_frames(order):
                return [frame for i in order for frame in groups[i]]

            frames = parse(b"".join(lines) + self.end)
            # Stress every counter and the LF within the unchanged 4096-byte pipe.
            receipt = {"code": -255, "exited_at": 1.7976931348623157e+308, "reaped": 2**64 - 1,
                       "drain_ms": 2**64 - 1, "rust_bootstraps": 9999, "read_frames": frames}
            if actions == self.actions:
                # The full deployed matrix overflowed the old 2048-character
                # read after a successful upgrade, before the hash/UUID join.
                legacy = json.dumps(receipt, sort_keys=True) + "\n"
                with self.assertRaises(json.JSONDecodeError):
                    json.loads(io.StringIO(legacy).read(2048))
            line = SMOKE["encode_supervisor_receipt"](receipt)
            self.assertLessEqual(len(line.encode("ascii")), 4096)
            decoded = SMOKE["read_supervisor_receipt"](io.StringIO(line))
            self.assertEqual(decoded, receipt)
            if 74 in actions:
                self.assertEqual((len(frames), len(line)), (164, 4093) if pending else (163, 4069))
                self.assert_projected_tabs_receipt(receipt, verify, rows, pending)
            if actions == self.actions:
                # The deployed order proves same-page Snapshot, Reload and Screenshot before Stop.
                # Wire capacity cannot admit an unscheduled row.
                stop = next(i for i, row in enumerate(frames) if row[3] == "relai_ui:stop")
                self.assertEqual([row[3] for row in frames[stop - 9:stop + 1]],
                                 ["relai_ui:start", "relai_ui:viewport", "relai_ui:interact", "relai_ui:snapshot", "relai_ui:reload", "relai_ui:screenshot", "relai_ui:navigate", "relai_ui:console", "relai_ui:console", "relai_ui:stop"])
                encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
                # Preserve the real schedule, growing only the synthetic counter.
                extra_digits = 4096 - len(line)
                exact_receipt = {**receipt, "rust_bootstraps": receipt["rust_bootstraps"] * 10 ** extra_digits}
                exact = encode(exact_receipt)
                self.assertEqual(len(exact), 4096)
                self.assertEqual(read(io.StringIO(exact)), exact_receipt)
                with self.assertRaisesRegex(RuntimeError, "proof bound"):
                    encode({**exact_receipt, "rust_bootstraps": exact_receipt["rust_bootstraps"] * 10})
                with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded an oversized line")):
                    with self.assertRaisesRegex(RuntimeError, "at EOF"):
                        read(io.StringIO(exact.replace(",", "0,", 1)))
                extra = [[2147483647 - 2000 - i, "tools/call", f"01234567-89ab-4def-8123-abcdef{i:06x}", "relai_read:default"]
                         for i in range(165 - len(frames))]
                one_more = [*frames, extra[0]]
                with self.assertRaises(RuntimeError):
                    verify(rows, one_more, withheld=True, pending_start=pending)
                expanded = {**receipt, "read_frames": one_more}
                expanded_size = {164: 4093, 165: 4169}[len(one_more)]
                if expanded_size <= SMOKE["SUPERVISOR_RECEIPT_LIMIT"]:
                    self.assertEqual(len(encode(expanded)), expanded_size)
                    self.assertEqual(read(io.StringIO(encode(expanded))), expanded)
                else:
                    with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                        encode(expanded)
                too_many = [*frames, *extra]
                with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                    encode({**receipt, "read_frames": too_many})
                routes = SMOKE["SUPERVISOR_ROUTES"]
                logical = [pid.to_bytes(4, "big") + uuid.UUID(key).bytes + bytes([routes.index((method, binding))])
                           for pid, method, key, binding in too_many]
                oversized = json.loads(line)
                oversized[4] = "v7:165:" + self.pack_supervisor_rows(logical)
                too_long = json.dumps(oversized, sort_keys=True, separators=(",", ":")) + "\n"
                self.assertEqual(len(too_long), 4169)
                with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded an oversized line")):
                    with self.assertRaises(RuntimeError):
                        read(io.StringIO(too_long))
            frames = decoded["read_frames"]
            registered = self.actions if 74 in actions else actions
            with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=registered):
                if 74 in actions:
                    with self.assertRaises(RuntimeError):
                        verify(rows, frames, withheld=True, pending_start=not pending)
                    # Only a running #26 moves #101 before #27. #73's
                    # independent schedule cannot justify a different order.
                    early = list(range(len(rows)))
                    early.insert(numbers.index(27), early.pop(numbers.index(101)))
                    moved, joined = [rows[i] for i in early], ordered_frames(early)
                    flags = {"withheld": True, "pending_start": pending, "pending_exec": True}
                    self.assertEqual(verify(moved, joined, **flags), [13, 27, 14, 15, 16, 23, 32])
                    with self.assertRaises(RuntimeError):
                        verify(moved, joined, withheld=True, pending_start=pending)
                    for wrong, private in ((rows, frames), (moved, frames), (moved[:2] + moved[3:], joined[:2] + joined[3:]),
                                           (moved[:3] + moved[2:], joined[:3] + joined[2:]),
                                           (moved[:2] + [moved[3], moved[2]] + moved[4:],
                                            joined[:2] + [joined[3], joined[2]] + joined[4:])):
                        with self.assertRaises(RuntimeError):
                            verify(wrong, private, **flags)
                self.assertEqual(verify(rows, frames, withheld=True, pending_start=pending), [13, 27, 14, 15, 16, 23, 32])
                if 485 in actions:
                    # Neither setup Edit can satisfy the other's PID/position.
                    tidy, commit = numbers.index(162), numbers.index(485)
                    self.assertEqual(numbers[tidy - 1:tidy + 2], [160, 162, 161])
                    self.assertEqual(numbers[commit - 1:commit + 2], [461, 485, 480])
                    order = list(range(len(rows)))
                    for slot in (tidy, commit):
                        with self.assertRaises(RuntimeError):
                            verify(rows, ordered_frames(order[:slot] + order[slot + 1:]),
                                   withheld=True, pending_start=pending)
                    order[tidy], order[commit] = order[commit], order[tidy]
                    with self.assertRaises(RuntimeError):
                        verify(rows, ordered_frames(order), withheld=True, pending_start=pending)
                    with self.assertRaises(RuntimeError):
                        verify([rows[i] for i in order], ordered_frames(order), withheld=True, pending_start=pending)
                    extra = b"RELAI_DEB_EDIT_DISPATCH=99999 tools/call 00000000-0000-4000-8000-000000099999\n"
                    with self.assertRaises(RuntimeError):
                        parse(lines[tidy] + lines[commit] + extra + self.end)
                if 550 in actions:
                    reversed_session = list(range(len(rows)))
                    i, j = numbers.index(550), numbers.index(520)
                    self.assertEqual(i + 1 + int(620 in actions) + int(570 in actions) + int(580 in actions) + int(590 in actions) + int(600 in actions) + int(632 in actions) + int(633 in actions), j)
                    reversed_session[i], reversed_session[j] = j, i
                    with self.assertRaises(RuntimeError):
                        verify([rows[k] for k in reversed_session], ordered_frames(reversed_session),
                               withheld=True, pending_start=pending)
                normal = [i for i, n in enumerate(numbers) if n not in (17, 23, 140)]
                self.assertEqual(verify([rows[i] for i in normal], ordered_frames(normal), withheld=False, pending_start=pending),
                                 [13, 27, 14, 15, 16, 32])
                for number in actions:
                    i = numbers.index(number)
                    bad = copy.deepcopy(frames)
                    index = sum(map(len, groups[:i]))
                    bad[index][3] = "relai_read:default"
                    with self.assertRaises(RuntimeError):
                        verify(rows, bad, withheld=True, pending_start=pending)
                    with self.assertRaises(RuntimeError):
                        verify(rows[:i] + rows[i + 1:], frames[:index] + frames[index + len(groups[i]):], withheld=True, pending_start=pending)
                    with self.assertRaises(RuntimeError):
                        parse(lines[i].replace(b"tools/call", b"resources/read") + self.end)
                    with self.assertRaises(RuntimeError):
                        parse(self.end + lines[i])

    def test_ui_network_compact_capture_and_withholding_have_exact_shapes(self):
        require_capture = SMOKE["require_installed_ui_network_result"]
        session, work = "ui_session", "work"
        root = "http://127.0.0.1:3000/"
        redacted = root + "owned-network.js?[redacted]"
        entry = {"at": "2026-12-16T01:20:30.000Z", "type": "http_error", "method": "GET",
                 "statusCode": 404, "url": redacted}
        body = {"ok": True, "action": "network", "workspace": SMOKE["PROJECT_ALIAS"],
                "sessionId": session, "url": root, "count": 1, "cleared": True,
                "networkEntries": [entry]}
        require_capture(body, session, work, root, redacted, clear=True)
        empty = {key: val for key, val in body.items() if key != "networkEntries"}
        empty.update(count=0, cleared=False)
        require_capture(empty, session, work, root, redacted, clear=False)
        for bad in ({"networkEntries": [{**entry, "url": root + "owned-network.js?private"}]},
                    {"networkEntries": [{**entry, "statusCode": 200}]},
                    {"networkEntries": [{**entry, "at": "private"}]}, {"networkEntries": [entry, entry]},
                    {"networkEntries": []}, {"sessionId": "foreign"}, {"work_id": "foreign"},
                    {"count": True}, {"cleared": False}, {"ordinal": 0}, {"consoleEntries": []}):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                require_capture({**body, **bad}, session, work, root, redacted, clear=True)
        with self.assertRaisesRegex(RuntimeError, "omit an empty"):
            require_capture({**empty, "networkEntries": []}, session, work, root, redacted, clear=False)
        fail = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        deny = SMOKE["require_withheld_reply"]
        deny({"result": {"isError": True, "structuredContent": fail}}, "ui-network", probe_id=639)
        for key in ("networkEntries", "sessionId", "url", "count", "cleared"):
            with self.assertRaisesRegex(RuntimeError, "exposed captured data"):
                deny({"result": {"isError": True, "structuredContent": {**fail, key: "private"}}}, "ui-network", probe_id=639)

    @staticmethod
    def envelope(frames):
        return {"code": 0, "exited_at": 123456.123456789, "reaped": 0, "drain_ms": 1000,
                "rust_bootstraps": 0, "read_frames": frames}

    def test_private_supervisor_envelope_is_exact_and_lossless(self):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        full = {**self.envelope(None), "code": -9, "reaped": 17, "rust_bootstraps": 1}
        line = encode(full)
        wire = [1, -9, 1000, 123456.123456789, None, 17]
        self.assertEqual(line, '[1,-9,1000,123456.123456789,null,17]\n')
        self.assertEqual(read(io.StringIO(line)), full)
        empty_frames = encode({**full, "read_frames": []})
        self.assertEqual(empty_frames, '[1,-9,1000,123456.123456789,"v7:000:",17]\n')
        self.assertEqual(read(io.StringIO(empty_frames)), {**full, "read_frames": []})
        precise = {**full, "code": -(2**200), "exited_at": -0.0, "reaped": 2**180}
        decoded = read(io.StringIO(encode(precise)))
        self.assertEqual(decoded, precise)
        self.assertEqual(decoded["exited_at"].hex(), "-0x0.0p+0")
        # Compare the actual JSON lengths independently. Drain and reaped
        # need not have equal magnitudes; an absent trace is not an empty one.
        counters = (0, 12, 100, 255, 256, 2**31, 2**32, 2**64 - 1, 2**64, 2**128, 2**300)
        for drain in counters:
            for reaped in counters:
                width = max(1, (max(drain, reaped).bit_length() + 7) // 8)
                pair = base64.b85encode(drain.to_bytes(width, "big") + reaped.to_bytes(width, "big")).decode()
                for frames, token in ((None, None), ([], "v7:000:")):
                    value = {**full, "drain_ms": drain, "reaped": reaped, "read_frames": frames}
                    plain = [1, -9, drain, full["exited_at"], token, reaped]
                    packed = [1, -9, pair, full["exited_at"], token]
                    choices = [json.dumps(row, separators=(",", ":")) + "\n" for row in (plain, packed)]
                    self.assertEqual(encode(value), min(choices, key=len))
                    self.assertEqual(read(io.StringIO(encode(value))), value)
        for name in ("drain_ms", "reaped"):
            huge = {**full, name: 10**3799, "exited_at": 5e-324}
            self.assertEqual(read(io.StringIO(encode(huge))), huge)
        # 'WDF' decodes as 'WDE' (100, 12), but is a partial-block alias.
        self.assertEqual(base64.b85decode("WDF"), b"\x64\x0c")
        self.assertEqual(encode({**full, "drain_ms": 100, "reaped": 12}),
                         '[1,-9,"WDE",123456.123456789,null]\n')
        for pair in ("", " ", "~~~~~", "é", "WDF", base64.b85encode(b"\x64").decode(),
                     base64.b85encode(b"\0\x64\0\x0c").decode(), "000", "1Lyz|", 0, True, None, []):
            with self.assertRaises(RuntimeError):
                read(io.StringIO(json.dumps([1, -9, pair, full["exited_at"], None], separators=(",", ":")) + "\n"))
        with self.assertRaisesRegex(RuntimeError, "not a canonical envelope"):
            read(io.StringIO('[1,-9,100,123456.123456789,null,12]\n'))
        for name in full:
            with self.assertRaises(RuntimeError):
                encode({k: v for k, v in full.items() if k != name})
        with self.assertRaises(RuntimeError):
            encode({**full, "f": None})
        # A legitimate old keyed receipt, even with a V6 frame string, cannot
        # pass the new positional envelope or reach the unchanged row decoder.
        legacy = {"b": 1, "c": -9, "d": 1000, "e": 123456.123456789, "f": "v7:000:", "r": 17}
        with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded an invalid envelope")):
            for bad in (legacy, full, "v7:000:", None, 6, [], [*wire, None],
                        *(wire[:i] + wire[i + 1:] for i in range(6))):
                with self.assertRaisesRegex(RuntimeError, "Malformed final supervisor receipt envelope"):
                    read(io.StringIO(json.dumps(bad, sort_keys=True, separators=(",", ":")) + "\n"))
        for i, values in enumerate(((-1, True), (False, -9.0), (-1, 1.0),
                                    (1, float("inf"), float("nan")), ([], True, 1), (-1, False))):
            for value in values:
                bad = wire[:i] + [value] + wire[i + 1:]
                with self.assertRaises(RuntimeError):
                    read(io.StringIO(json.dumps(bad, separators=(",", ":")) + "\n"))
        for bad in (line.replace("[1,", "[ 1,"), line.replace("123456.123456789", "123456.1234567890"),
                    empty_frames.replace('"v7:', '"\\u00767:')):
            with self.assertRaisesRegex(RuntimeError, "not a canonical envelope"):
                read(io.StringIO(bad))

    def pack_supervisor_rows(self, rows, *, version=7):
        # Independent wire oracle: spell the logical fields as bits, starting
        # from the full 21-byte PID/UUID/route rows supplied by the test.
        fields = []
        for row in rows:
            self.assertEqual(len(row), 21)
            self.assertEqual(row[10] >> 4, 4)
            self.assertEqual(row[0] >> 7, 0)
            pid_bits = f"{int.from_bytes(row[:4], 'big'):031b}"
            uuid_bits = f"{int.from_bytes(row[4:20], 'big'):0128b}"
            route_width = 6 if version == 7 else 7
            self.assertLess(row[20], 1 << route_width)
            if version == 5:
                reduced = uuid_bits[:48] + uuid_bits[52:]
            else:
                self.assertEqual(uuid_bits[64:66], "10")
                reduced = uuid_bits[:48] + uuid_bits[52:64] + uuid_bits[66:]
            fields.append(pid_bits + reduced + f"{row[20]:0{route_width}b}")
            self.assertEqual(len(fields[-1]), {5: 162, 6: 160, 7: 159}[version])
        bits = "".join(fields)
        bits += "0" * (-len(bits) % 8)
        raw = bytes(int(bits[i:i + 8], 2) for i in range(0, len(bits), 8))
        return base64.b85encode(raw).decode()

    def test_private_receipt_method_and_binding_codec_is_exact_and_closed(self):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        markers = SMOKE["TRACE_BINDINGS"]
        names = [binding for binding, _ in markers.values()
                 if binding not in ("relai_browser:tabs", "relai_publish:push", "relai_computer:displays")
                 and ("tools/call", binding) not in SMOKE["SUPERVISOR_V11_ROUTES"]
                 and ("tools/call", binding) not in SMOKE["SUPERVISOR_V12_ROUTES"]]
        pairs = [("tools/call", name) for name in names] + [("resources/read", "relai_read:default")]
        # Check the full old Cartesian codec domain against the actual sender.
        # A known method and known binding do not authorize an impossible pair.
        for prefix, (name, _) in markers.items():
            for method in ("resources/read", "tools/call"):
                correlation = "00000000-0000-4000-8000-000000000016"
                frame = [12345, method, correlation, name]
                log = prefix + f"12345 {method} {correlation}\n".encode() + self.end
                if method == "tools/call" or prefix == SMOKE["READ_TRACE_PREFIX"]:
                    self.assertEqual(SMOKE["private_read_dispatches"](log), [frame])
                    self.assertEqual(read(io.StringIO(encode(self.envelope([frame])))), self.envelope([frame]))
                else:
                    with self.assertRaisesRegex(RuntimeError, "installed action dispatch frame was invalid"):
                        SMOKE["private_read_dispatches"](log)
                    with self.assertRaisesRegex(RuntimeError, "Unknown installed dispatch method/binding pair"):
                        encode(self.envelope([frame]))
        # Exercise the independent resources/read tuple first, not at the tail.
        frames = [[2147483647 - i, method, f"00000000-0000-4000-8000-{i:012d}", name]
                  for i, (method, name) in enumerate([pairs[-1], *pairs[:-1]])]
        receipt = self.envelope(frames)
        line = encode(copy.deepcopy(receipt))
        self.assertEqual(read(io.StringIO(line)), receipt)
        wire = json.loads(line)
        expected = [pid.to_bytes(4, "big") + uuid.UUID(key).bytes + bytes([pairs.index((method, name))])
                    for pid, method, key, name in frames]
        self.assertEqual(wire[4], f"v7:{len(expected):03d}:" + self.pack_supervisor_rows(expected))
        identity = expected[0][:20]

        def invalid_row(row, message=""):
            invalid_wire = copy.deepcopy(wire)
            invalid_wire[4] = (wire[4][:7] + self.pack_supervisor_rows([row, *expected[1:]])
                               if isinstance(row, bytes) else row)
            with self.assertRaisesRegex(RuntimeError, message):
                read(io.StringIO(json.dumps(invalid_wire, sort_keys=True, separators=(",", ":")) + "\n"))

        # Reject canonical spellings of earlier widths and unknown ordinals.
        legacy = base64.urlsafe_b64encode(identity).decode("ascii")[:-1]
        invalid_row(legacy + "100")
        old = [row[:20] + bytes([names.index(frame[3]) + (64 if frame[1] == "resources/read" else 0)])
               for row, frame in zip(expected, frames)]
        wide = [row[:-1] + bytes([((row[20] >> 6) << 7) | (row[20] & 63)]) for row in old]
        invalid_row(f"v2:{len(wide):03d}:" + base64.b85encode(b"".join(wide)).decode())
        v3_rows = [row[:10].hex() + f"{row[10] & 15:x}" + row[11:].hex() for row in wide]
        v3_raw = bytes.fromhex("".join(v3_rows) + "0" * (len(wide) % 2))
        invalid_row(f"v3:{len(wide):03d}:" + base64.b85encode(v3_raw).decode())
        v4_bits = "".join(f"{int(row, 16):0163b}" for row in v3_rows)
        v4_bits += "0" * (-len(v4_bits) % 8)
        v4_raw = bytes(int(v4_bits[i:i + 8], 2) for i in range(0, len(v4_bits), 8))
        invalid_row(f"v4:{len(wide):03d}:" + base64.b85encode(v4_raw).decode())
        for version in (5, 6):
            invalid_row(f"v{version}:{len(old):03d}:" + self.pack_supervisor_rows(old, version=version),
                        "Malformed supervisor frame sequence")
        for tag in ("v6", "v8", "V7", "07"):
            invalid_row(tag + wire[4][2:], "Malformed supervisor frame sequence")
        for ordinal in range(len(pairs), 64):
            invalid_row(identity + bytes([ordinal]), "Unknown installed dispatch route ordinal")
        with mock.patch.dict(encode.__globals__, SUPERVISOR_ROUTES=tuple(pairs[:-1])):
            invalid_row(expected[0], "Unknown installed dispatch route ordinal")
        for invalid in (-1, 2, False, True, 1.0, "0", "tools/call", "resources/read", None, 0):
            invalid_row([legacy, invalid, 0])
        for invalid in (-1, len(names), False, True, 1.0, "0", names[0], None, 0):
            invalid_row([legacy, 0, invalid])
        for expanded in (tuple(("tools/call", str(i)) for i in range(65)), (pairs[0], pairs[0])):
            with mock.patch.dict(encode.__globals__, SUPERVISOR_ROUTES=expanded):
                with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                    encode(self.envelope([]))
                with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded an invalid table")):
                    with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                        read(io.StringIO(line))
        for malformed in ([*frames[0][:3], "unknown"], frames[0][:-1], [*frames[0], 0],
                          [frames[0][0], "tools/list", *frames[0][2:]],
                          [frames[0][0], 1, *frames[0][2:]]):
            with self.assertRaises(RuntimeError):
                encode(self.envelope([malformed]))

    def test_supervisor_round_trips_only_canonical_pid_and_v4_uuid_base85(self):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        ids = [f"abcdef01-2345-4678-{variant}abc-def012345678" for variant in "89ab"]
        ids.append("fbffffff-ffff-4fff-bfff-ffffffffffff")
        rows = [[2147483647 - i, "tools/call", key, "relai_read:default"] for i, key in enumerate(ids)]
        receipt = self.envelope(rows)
        wire = json.loads(encode(receipt))
        expected = ("|NsC0SDW4fMvBh`UT=5_8Y?^j|NsB`uQ$8|jTN36yx#B<G*);6|NsB(UT=5_8Y?_idA;ByXsqxD"
                    "|NsBWyx#B<G*)=(^LxNZ(OKXR|NsAgfB*mg|NsC0|NsC0|Nr;^")
        self.assertEqual(wire[4], "v7:005:" + expected)
        raw_rows = [pid.to_bytes(4, "big") + uuid.UUID(key).bytes + b"\x00" for pid, _, key, _ in rows]
        self.assertEqual(expected, self.pack_supervisor_rows(raw_rows))
        # Check the two retained variant bits independently of differing PID/UUIDs.
        for variant in "89ab":
            row = [2147483647, "resources/read", f"fbffffff-ffff-4fff-{variant}fff-ffffffffffff",
                   "relai_read:default"]
            only_variant_differs = self.envelope([row])
            encoded_row = encode(only_variant_differs)
            ordinal = 63  # Frozen V7 resources/read pair, unchanged by later route tables.
            independent = [row[0].to_bytes(4, "big") + uuid.UUID(row[2]).bytes + bytes([ordinal])]
            self.assertEqual(json.loads(encoded_row)[4], "v7:001:" + self.pack_supervisor_rows(independent))
            self.assertEqual(read(io.StringIO(encoded_row)), only_variant_differs)
        self.assertEqual(read(io.StringIO(encode(receipt))), receipt)
        mixed = self.envelope([rows[i] for i in (4, 1, 0, 3, 2)])
        self.assertNotEqual(encode(mixed), encode(receipt))
        self.assertEqual(read(io.StringIO(encode(mixed))), mixed)
        full = ids[0]
        raw = full.replace("-", "")
        for bad in [None, True, 1, "", expected, raw, full.upper(), full + "\n", full + "-", "-" + full,
                    full.replace("-4", "-5"), full.replace("-8", "-c"), full.replace("1-2", "-12")]:
            with self.assertRaises(RuntimeError):
                encode(self.envelope([[1, "tools/call", bad, "relai_read:default"]]))
        self.assertEqual(read(io.StringIO(encode(self.envelope([[1, *rows[0][1:]]]))))["read_frames"][0][0], 1)
        for bad_pid in (None, False, True, 0, -1, 1.0, "1", 2**31, 2**32 - 1):
            with self.assertRaises(RuntimeError):
                encode(self.envelope([[bad_pid, *rows[0][1:]]]))
        for bad_row in (wire[4][0][:-1], [*wire[4][0], 0], rows[0]):
            with self.assertRaises(RuntimeError):
                SMOKE["supervisor_binding_codec"]({"read_frames": [bad_row]}, decoding=True)
        # The elided nibble must be fixed before packing, even if the
        # private codec is called independently of the log parser.
        for version in "012356789abcdef":
            invalid = full.replace("-4", "-" + version)
            with self.assertRaises(RuntimeError):
                SMOKE["private_read_dispatches"](b"RELAI_DEB_READ_DISPATCH=1 tools/call " +
                                                  invalid.encode() + b"\n" + self.end)
            with self.assertRaises(RuntimeError):
                encode(self.envelope([[1, "tools/call", invalid, "relai_read:default"]]))
        # Neither incoming text path can discard an unchecked variant.
        for nibble in "01234567cdef":
            invalid = full.replace("-8", "-" + nibble)
            with self.assertRaises(RuntimeError):
                SMOKE["private_read_dispatches"](b"RELAI_DEB_READ_DISPATCH=1 tools/call " +
                                                  invalid.encode() + b"\n" + self.end)
            with self.assertRaisesRegex(RuntimeError, "Malformed dispatch correlation"):
                encode(self.envelope([[1, "tools/call", invalid, "relai_read:default"]]))
        wrong_pid = self.pack_supervisor_rows([b"\x00" * 4 + uuid.UUID(full).bytes + b"\x00"])
        for bad_pid in (2**31, 2**32 - 1):
            # A full-width v3 row cannot disguise a high PID bit as v7.
            row = bad_pid.to_bytes(4, "big") + uuid.UUID(full).bytes + b"\x00"
            digits = row[:10].hex() + f"{row[10] & 15:x}" + row[11:].hex()
            wire_old = "v3:001:" + base64.b85encode(bytes.fromhex(digits + "0")).decode()
            with self.assertRaises(RuntimeError):
                SMOKE["supervisor_binding_codec"]({"read_frames": wire_old}, decoding=True)
        first = json.loads(encode(self.envelope(rows[:1])))[4][7:]
        self.assertEqual(len(first), 25)
        current_raw = base64.b85decode(first)
        oversized_tail = base64.b85encode(current_raw + b"\x01").decode()
        # A one-row v7 receipt has one zero pad bit. Keep length and canonical
        # base85 correct so rejection is specifically the bad bit.
        nonzero_tail = base64.b85encode(current_raw[:-1] + bytes([current_raw[-1] | 1])).decode()
        with self.assertRaisesRegex(RuntimeError, "Noncanonical supervisor frame padding"):
            read(io.StringIO(json.dumps([*wire[:4], "v7:001:" + nonzero_tail, wire[5]],
                                       separators=(",", ":")) + "\n"))
        v5_tail = bytearray(base64.b85decode(self.pack_supervisor_rows(raw_rows[:1], version=5)))
        v5_tail[-1] |= 1  # Former v5 tail padding is not valid in the new wire.
        old_bad_pad = "v5:001:" + base64.b85encode(v5_tail).decode()
        with self.assertRaisesRegex(RuntimeError, "Malformed supervisor frame sequence"):
            read(io.StringIO(json.dumps([*wire[:4], old_bad_pad, wire[5]], separators=(",", ":")) + "\n"))
        for bad in [None, True, 1, "", full, raw, first[:-1], first + "A", first + "\n", first + "==",
                    first[:-1] + "é", first[:-1] + " ", first[:-1] + "０", first[:-1] + "\n",
                    first[:-1] + "/", first[:-1] + '"', first[:-1] + "\\", "~~~~~" + first[5:],
                    oversized_tail, wrong_pid]:
            invalid = copy.deepcopy(wire)
            invalid[4] = "v7:001:" + bad if isinstance(bad, str) else [bad]
            with self.assertRaises(RuntimeError):
                SMOKE["supervisor_binding_codec"]({"read_frames": invalid[4]}, decoding=True)
            with self.assertRaises(RuntimeError):
                read(io.StringIO(json.dumps(invalid, sort_keys=True, separators=(",", ":")) + "\n"))

    def test_supervisor_framing_rejects_missing_or_duplicate_rows_and_excess_bytes(self):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        frames = [[i + 1, "tools/call", f"00000000-0000-4000-8000-{i:012d}", "relai_read:default"]
                  for i in range(128)]
        receipt = self.envelope(frames)
        line = encode(receipt)
        self.assertEqual(read(io.StringIO(line)), receipt)
        self.assertEqual(read(io.StringIO(encode(self.envelope([])))), self.envelope([]))
        envelope = json.loads(line)
        wire = envelope[4]
        self.assertEqual(wire[:7], "v7:128:")
        logical = [pid.to_bytes(4, "big") + uuid.UUID(key).bytes + b"\x00" for pid, _, key, _ in frames]
        self.assertEqual(wire[7:], self.pack_supervisor_rows(logical))
        # Replace exactly one logical row, not a 41-nibble slice of the
        # packed stream. Prove duplicate PID and UUID rejection separately
        # even with a well-formed length, padding and canonical base85.
        for repeated in (logical[0], logical[0][:4] + logical[1][4:],
                         logical[1][:4] + logical[0][4:]):
            duplicate = wire[:7] + self.pack_supervisor_rows([logical[0], repeated, *logical[2:]])
            self.assertEqual(len(duplicate), len(wire))
            invalid = json.dumps([*envelope[:4], duplicate, envelope[5]], separators=(",", ":")) + "\n"
            with self.assertRaisesRegex(RuntimeError, r"^Duplicate supervisor dispatch identity\.$"):
                SMOKE["supervisor_binding_codec"]({"read_frames": duplicate}, decoding=True)
            with self.assertRaisesRegex(RuntimeError, r"^Duplicate supervisor dispatch identity\.$"):
                read(io.StringIO(invalid))
        # Eight rows have a partial Base85 terminal group; the alias
        # decodes to the same bytes but is not the canonical spelling.
        partial = json.loads(encode(self.envelope(frames[:8])))
        token = partial[4]
        alias = token[:-1] + ">"
        self.assertNotEqual(token, alias)
        self.assertEqual(base64.b85decode(token[7:]), base64.b85decode(alias[7:]))
        partial[4] = alias
        with self.assertRaisesRegex(RuntimeError, "Noncanonical supervisor frame sequence"):
            read(io.StringIO(json.dumps(partial, separators=(",", ":")) + "\n"))
        padded = wire[:7] + base64.b85encode(base64.b85decode(wire[7:]) + b"\x00").decode()
        for bad in (wire[:-1], wire[:-26], wire + wire[7:33], wire.replace("128:", "127:"),
                    wire.replace("128:", "１２８:"), wire.replace("v7:", "v1:"), wire.replace("v7:", "v2:"),
                    wire.replace("v7:", "v3:"), wire.replace("v7:", "v4:"), wire.replace("v7:", "v5:"),
                    wire.replace("v7:", "v6:"), wire[7:],
                    padded, [wire[7:33]], wire + "="):
            with self.assertRaises(RuntimeError):
                read(io.StringIO(json.dumps([*envelope[:4], bad, envelope[5]], separators=(",", ":")) + "\n"))
        for bad in ([frames[0], frames[0]], [frames[0], [1, *frames[1][1:]]],
                    [frames[0], [2, *frames[0][1:]]]):
            with self.assertRaises(RuntimeError):
                encode(self.envelope(bad))
        with self.assertRaises(RuntimeError):
            encode({**receipt, "padding": "x" * 600})

    @unittest.skipUnless(sys.platform.startswith("linux") and hasattr(os, "memfd_create"),
                         "requires a standalone in-memory Linux proof script")
    def test_standalone_clean_runtime_entry_reaches_bounded_profile_cleanup(self):
        # Execute the exact unmodified smoke bytes with the same positional
        # (non-release) CLI as Docker. The isolated file has no siblings, no
        # live profile, and no GUI package or installed subprocess.
        source = Path(SMOKE["__file__"]).read_bytes()
        fd = os.memfd_create("desktop-smoke.py", os.MFD_CLOEXEC)
        try:
            with os.fdopen(os.dup(fd), "wb") as body:
                body.write(source)
            standalone = f"/proc/self/fd/{fd}"
            self.assertFalse(Path(standalone).with_name("verify-linux-native-deb-upgrade.py").exists())
            binary = b"synthetic desktop bytes"
            primary = RuntimeError("original synthetic profile assertion")
            profile = mock.Mock(name="synthetic temporary profile")
            profile.name = "/relai-only-in-memory-profile"
            profile.cleanup.side_effect = OSError(errno.ENOTEMPTY, "private-profile-path")
            gi = mock.Mock()
            repository = mock.Mock()
            original_open = Path.open
            original_text = Path.read_text

            def read_binary(path, *args, **kwargs):
                return io.BytesIO(binary) if path == SMOKE["BINARY"] else original_open(path, *args, **kwargs)

            def read_text(path, *args, **kwargs):
                return f"Exec={SMOKE['BINARY']}\n" if path == SMOKE["LAUNCHER"] else original_text(path, *args, **kwargs)

            with (
                mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted",
                                             "DISPLAY": ":fixture", "DBUS_SESSION_BUS_ADDRESS": "fixture",
                                             "GSETTINGS_BACKEND": "memory"}, clear=True),
                mock.patch.dict(sys.modules, {"gi": gi, "gi.repository": repository}),
                mock.patch.object(sys, "argv", [standalone, hashlib.sha256(binary).hexdigest()]),
                mock.patch.object(sys, "stderr", io.StringIO()) as stderr,
                mock.patch.object(os, "geteuid", return_value=1000),
                mock.patch.object(subprocess, "check_output", return_value="installed") as package,
                mock.patch.object(subprocess, "Popen") as desktop,
                mock.patch.object(Path, "open", read_binary),
                mock.patch.object(Path, "read_text", read_text),
                mock.patch.object(Path, "mkdir", side_effect=primary),
                mock.patch.object(tempfile, "TemporaryDirectory", return_value=profile) as temporary,
            ):
                with self.assertRaises(RuntimeError) as observed:
                    runpy.run_path(standalone, run_name="__main__")
                self.assertIs(observed.exception, primary)
                self.assertIn(f"proof cleanup failure (profile): OSError errno={errno.ENOTEMPTY}", stderr.getvalue())
                self.assertNotIn("private-profile-path", stderr.getvalue())
                temporary.assert_called_once_with(prefix="relai-ci-installed-")
                profile.cleanup.assert_called_once_with()
                package.assert_called_once_with(["dpkg-query", "-W", "-f=${db:Status-Status}", SMOKE["PACKAGE"]], text=True)
                desktop.assert_not_called()
        finally:
            os.close(fd)

    def test_failed_upgrade_keeps_primary_error_and_cleanup_is_not_a_pass(self):
        cleanup = SMOKE["cleanup_step"]
        late = mock.Mock(side_effect=OSError(errno.ENOTEMPTY, "private-profile-path"))
        first = RuntimeError("original installed call assertion")
        with mock.patch.object(sys, "stderr", io.StringIO()) as stderr:
            with self.assertRaises(RuntimeError) as raised:
                try:
                    raise first
                finally:
                    cleanup("proof directory", late)
            self.assertIs(raised.exception, first)
            self.assertIn(f"proof directory): OSError errno={errno.ENOTEMPTY}", stderr.getvalue())
            self.assertNotIn("private-profile-path", stderr.getvalue())
        with self.assertRaises(OSError):
            cleanup("proof directory", late)

    @unittest.skipUnless(sys.platform == "linux" and hasattr(os, "pidfd_open"), "Linux subreaper")
    def test_supervisor_reaps_adopted_guest_while_preserving_the_live_app_and_its_status(self):
        # Make the guest an orphan while the app stays live. It cannot exit
        # until the test has observed both identities under the subreaper.
        app = textwrap.dedent("""
            import os, select, sys, time
            read_end, write_end = os.pipe()
            controller = os.fork()
            if controller == 0:
                os.close(read_end)
                guest = os.fork()
                if guest == 0:
                    os.close(write_end)
                    ready = select.select([sys.stdin], [], [], 5)[0]
                    os._exit(0 if ready and os.read(0, 1) == b'x' else 1)
                os.write(write_end, str(guest).encode())
                os._exit(0)
            os.close(write_end)
            guest = int(os.read(read_end, 100))
            os.waitpid(controller, 0)
            print(os.getpid(), guest, flush=True)
            deadline = time.monotonic() + 5
            while os.path.exists(f'/proc/{guest}') and time.monotonic() < deadline:
                time.sleep(0.01)
            sys.exit(99 if os.path.exists(f'/proc/{guest}') else int(sys.argv[1]))
        """)
        supervisor = textwrap.dedent("""
            import runpy, subprocess, sys
            smoke = runpy.run_path(sys.argv[1])
            smoke["become_subreaper"]()
            app = subprocess.Popen([sys.executable, "-I", "-c", sys.argv[2], sys.argv[3]])
            code, reaped = smoke["wait_owned_desktop"](app, 7)
            print(code, app.returncode, reaped, smoke["drain_adopted_children"](2)[0], flush=True)
        """)
        for status in (0, 37):
            command = [sys.executable, "-I", "-c", supervisor, SMOKE["__file__"], app, str(status)]
            with self.subTest(status=status), subprocess.Popen(
                    command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
                self.assertTrue(select.select([process.stdout], [], [], 5)[0])
                desktop, guest = map(int, process.stdout.readline(100).split())
                for pid in (desktop, guest):
                    self.assertEqual(SMOKE["process_identity"](pid)[0], process.pid)
                    fd = os.pidfd_open(pid)
                    try:
                        self.assertFalse(select.select([fd], [], [], 0)[0])
                    finally:
                        os.close(fd)
                self.assertIsNone(process.poll())
                output, _ = process.communicate(b"x", timeout=10)
                self.assertEqual(process.returncode, 0)
                self.assertEqual(output, f"{status} {status} 1 0\n".encode())

    @unittest.skipUnless(sys.platform == "linux" and hasattr(os, "pidfd_open"), "Linux upgrade supervisor")
    def test_failed_upgrade_drains_only_verified_desktop_before_profile_cleanup(self):
        # Synthetic app + descendant in a private subreaper. The descendant
        # exits only after the original app exits; no GUI or installed files.
        app = textwrap.dedent("""
            import os, select, sys
            owner = os.pidfd_open(os.getpid())
            guest = os.fork()
            if guest == 0:
                os._exit(0 if select.select([owner], [], [], 5)[0] else 1)
            print(os.getpid(), guest, flush=True)
            if select.select([sys.stdin], [], [], 5)[0]:
                sys.stdin.buffer.read(1)
        """)
        supervisor = textwrap.dedent("""
            import runpy, subprocess, sys
            smoke = runpy.run_path(sys.argv[1])
            smoke["become_subreaper"]()
            child = subprocess.Popen([sys.executable, "-I", "-c", sys.argv[2]])
            child.wait(timeout=7)
            print(smoke["drain_adopted_children"](2)[0], flush=True)
        """)
        command = [sys.executable, "-I", "-c", supervisor, SMOKE["__file__"], app]
        for owned in (True, False):
            with self.subTest(owned=owned), subprocess.Popen(
                    command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
                self.assertTrue(select.select([process.stdout], [], [], 5)[0])
                pid, guest = map(int, process.stdout.readline(100).split())
                self.assertEqual(SMOKE["process_identity"](pid)[0], process.pid)
                pidfd, guestfd = os.pidfd_open(pid), os.pidfd_open(guest)
                try:
                    close = mock.Mock(side_effect=lambda *_: process.stdin.close())
                    drain = SMOKE["drain_failed_desktop"]
                    with mock.patch.dict(drain.__globals__, managed_windows=lambda _: [(10, pid if owned else process.pid)],
                                         request_normal_close=close, CLOSE_TIMEOUT_S=2, DRAIN_TIMEOUT_S=3):
                        drain(process, pid, pidfd, {}, False)
                    self.assertEqual(close.call_count, int(owned))
                    self.assertFalse(SMOKE["app_is_alive"](pidfd))
                    self.assertFalse(SMOKE["app_is_alive"](guestfd))
                    self.assertEqual(process.stdout.read(8), b"1\n")
                finally:
                    os.close(guestfd)
                    os.close(pidfd)

    def test_missing_status_child_drain_can_diagnose_but_never_replace_the_witness(self):
        self.assertGreater(len(SMOKE["STATUS_OBSERVATIONS"]), 1)
        for probe in (SMOKE["STATUS_OBSERVATIONS"][0], 261):
            reply = json.dumps({"id": probe, "result": {
                "isError": False, "structuredContent": {"ok": True},
            }}).encode()
            require_witness = SMOKE["require_action_child_witnesses"]
            with self.assertRaises(SMOKE["MissingWorkStatusChild"]) as missing:
                require_witness({}, 1, probe, status=200, response=reply, prior_status_pids=(1234567,))
            primary = missing.exception
            self.assertRegex(str(primary), r"observed=0, shape=zero, response=tool-success")
            with self.assertRaises(RuntimeError) as wrong:
                require_witness({(1234567, 1): False}, 1, probe, status=200, response=reply,
                                prior_status_pids=primary.prior_pids)
            self.assertNotIsInstance(wrong.exception, SMOKE["MissingWorkStatusChild"])

            def frame(pid, binding="relai_work:status"):
                return [pid, "tools/call", f"00000000-0000-4000-8000-{pid:012d}", binding]

            previous, extra = frame(1234567), frame(1234568)
            for frames, expected, drained, valid in (
                ([previous, extra], "unjoined-one", True, True),
                ([previous, frame(1234569, "relai_inspect:hover")], "none", True, True),
                ([extra], "ambiguous", True, True),
                ([previous, extra, frame(1234569)], "ambiguous", True, True),
                ([previous, extra], "unavailable", False, True),
                ([previous, extra], "unavailable", True, False),
            ):
                with self.subTest(probe=probe, expected=expected, drained=drained, valid=valid):
                    supervisor = mock.Mock()
                    wire = SMOKE["encode_supervisor_receipt"](self.envelope(frames)).encode()
                    supervisor.stdout = io.BytesIO(wire if valid else wire[:-1])
                    cleanup = SMOKE["cleanup_step"]
                    drain = mock.Mock(side_effect=None if drained else OSError(errno.ENOTEMPTY, "private-cleanup-path"))
                    report = SMOKE["drain_failed_fresh_proof"]
                    with mock.patch.dict(report.__globals__, require_service_port_closed=lambda: None,
                                         drain_failed_desktop=drain), mock.patch.object(sys, "stderr", io.StringIO()) as stderr:
                        with self.assertRaises(RuntimeError) as repeated:
                            try:
                                raise primary
                            finally:
                                cleanup("desktop drain", report, supervisor, 1, 2, {}, False, primary)
                        self.assertIs(repeated.exception, primary)
                        output = stderr.getvalue()
                        self.assertIn(f"probe={probe} dispatch={expected} cleanup="
                                      f"{'drained' if drained else 'unconfirmed'}", output)
                        for private in ("1234567", "1234568", "00000000-0000", "private-cleanup-path"):
                            self.assertNotIn(private, output)
                    drain.assert_called_once_with(supervisor, 1, 2, {}, False)

    def test_final_supervisor_receipt_requires_one_bounded_line_and_eof(self):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        limit = SMOKE["SUPERVISOR_RECEIPT_LIMIT"]
        self.assertEqual(limit, 4096)
        frames = [[i + 1, "tools/call", f"00000000-0000-4000-8000-{i:012d}", "relai_read:default"]
                  for i in range(163)]
        self.assertEqual(SMOKE["SUPERVISOR_MAX_ROWS"], len(frames))
        payload = {**self.envelope(frames), "exited_at": 0.0, "drain_ms": 0}
        smallest = encode({**payload, "read_frames": []})
        self.assertEqual(len(smallest), SMOKE["SUPERVISOR_MIN_ENVELOPE"])
        self.assertEqual(len(encode(payload)), 4074)
        # Fill the savings with a synthetic counter, not extra rows, so
        # exact-limit and one-byte-over checks still exercise real framing.
        payload["rust_bootstraps"] = 10 ** (limit - len(encode(payload)))
        exact = encode(payload)
        overflow = [*frames, [164, "tools/call", "00000000-0000-4000-8000-000000000164", "relai_read:default"]]
        with self.assertRaises(RuntimeError):
            SMOKE["supervisor_binding_codec"]({"read_frames": overflow}, decoding=False)
        wire = "v7:164:" + self.pack_supervisor_rows(
            [pid.to_bytes(4, "big") + uuid.UUID(key).bytes + b"\x00" for pid, _, key, _ in overflow])
        self.assertEqual(len(smallest.replace("v7:000:", wire)), limit + 3)
        with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded an excessive count")):
            with self.assertRaises(RuntimeError):
                SMOKE["supervisor_binding_codec"]({"read_frames": wire}, decoding=True)
        self.assertEqual(len(exact), limit)
        # Always packing zero counters would turn this valid line into 4098 bytes.
        self.assertEqual(json.loads(exact)[2::3], [0, 0])
        self.assertEqual(read(io.StringIO(exact)), payload)
        for bad in ("", exact[:-1], exact + "x", exact[:-1] + " \n", "{}\n{}\n", "{}\n ", "[]\n",
                    "{\n", '{"a":1,"a":2}\n', '{"field":"é"}\n'):
            with self.assertRaises((RuntimeError, ValueError)):
                read(io.StringIO(bad))

    def test_two_more_dispatches_fit_only_with_an_exact_bounded_pid_prefix(self):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        routes = SMOKE["SUPERVISOR_ROUTES"]
        # The Console route is the last free ordinal. Keep its two independent
        # calls, one resources/read, all four UUIDv4 variants and full PID bounds.
        console = ("tools/call", "relai_ui:console")
        self.assertIn(console, routes)
        self.assertEqual(len(routes), 64)
        with mock.patch.dict(encode.__globals__, SUPERVISOR_ROUTES=routes):
            for prefix in range(4):
                frames = [[(prefix << 29) + ((1 << 29) - 1 if row == 0 else row + 1), route[0],
                           f"01234567-89ab-4def-{'89ab'[row % 4]}123-{row:012x}", route[1]]
                          for row, route in enumerate([routes[-1], *[routes[0]] * 161, console, console])]
                receipt = {**self.envelope(frames), "code": -255, "exited_at": 1.7976931348623157e+308,
                           "reaped": 2**64 - 1, "drain_ms": 2**64 - 1, "rust_bootstraps": 9999}
                self.assertEqual(len(frames), 164)
                for count, expected, version in ((162, 4094, 7), (163, 4069, 8), (164, 4093, 8)):
                    value = {**receipt, "read_frames": frames[:count]}
                    line = encode(value)
                    self.assertEqual(len(line), expected)
                    token = json.loads(line)[4]
                    self.assertTrue(token.startswith(f"v{version}:{count:03d}:"))
                    self.assertEqual(read(io.StringIO(line)), value)
                    if version == 8:
                        raw = base64.b85decode(token[7:])
                        logical = [pid.to_bytes(4, "big") + uuid.UUID(key).bytes + bytes([routes.index((method, binding))])
                                   for pid, method, key, binding in value["read_frames"]]
                        old_rows = base64.b85decode(self.pack_supervisor_rows(logical))
                        old_bits = "".join(f"{byte:08b}" for byte in old_rows)
                        expected = f"{prefix:02b}00" + "".join(old_bits[i + 2:i + 159] for i in range(0, count * 159, 159))
                        self.assertEqual("".join(f"{byte:08b}" for byte in raw), expected + "0" * (-len(expected) % 8))
                        if len(expected) % 8:
                            wire = json.loads(line)
                            wire[4] = token[:7] + base64.b85encode(raw[:-1] + bytes([raw[-1] | 1])).decode("ascii")
                            with self.assertRaisesRegex(RuntimeError, "Noncanonical supervisor frame padding"):
                                read(io.StringIO(json.dumps(wire, separators=(",", ":")) + "\n"))
                        wire = json.loads(line)
                        wire[4] = token[:7] + base64.b85encode(bytes([raw[0] | 16]) + raw[1:]).decode("ascii")
                        with self.assertRaisesRegex(RuntimeError, "not a canonical envelope"):
                            read(io.StringIO(json.dumps(wire, separators=(",", ":")) + "\n"))
                # The independently witnessed Compose coordinators can use a
                # different prefix, without changing their real route or PID.
                crossed = frames[:]
                for index in (14, 52):
                    crossed[index] = [((prefix + 1) % 4 << 29) + index + 1, "tools/call",
                                      crossed[index][2], "relai_compose:default"]
                variant = {**receipt, "read_frames": crossed}
                self.assertEqual(len(encode(variant)), 4093)
                self.assertEqual(read(io.StringIO(encode(variant))), variant)
                exact = encode({**receipt, "rust_bootstraps": 9999000})
                self.assertEqual(len(exact), 4096)
                self.assertEqual(read(io.StringIO(exact)), {**receipt, "rust_bootstraps": 9999000})
                with self.assertRaisesRegex(RuntimeError, "proof bound"):
                    encode({**receipt, "rust_bootstraps": 99990000})
                with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded an oversized line")):
                    with self.assertRaisesRegex(RuntimeError, "at EOF"):
                        read(io.StringIO(exact.replace(",", "0,", 1)))
                different_prefix = [((prefix + 1) % 4 << 29) + 1, *frames[-1][1:]]
                with self.assertRaisesRegex(RuntimeError, "proof bound"):
                    encode({**receipt, "read_frames": [*frames[:-1], different_prefix]})
                with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                    encode({**receipt, "read_frames": [*frames, frames[-1]]})
                # V7 still has priority whenever it fits, including 163 rows.
                small = self.envelope(frames[:163])
                canonical = encode(small)
                self.assertTrue(json.loads(canonical)[4].startswith("v7:163:"))
                alternate = SMOKE["supervisor_binding_codec"](small, decoding=False, compact_pids=True)
                wire = json.loads(canonical)
                wire[4] = alternate["read_frames"]
                with self.assertRaisesRegex(RuntimeError, "not a canonical envelope"):
                    read(io.StringIO(json.dumps(wire, separators=(",", ":")) + "\n"))

    def assert_projected_tabs_receipt(self, receipt, verify, observations, pending):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        frames = receipt["read_frames"][:]
        stop = next(i for i, frame in enumerate(frames) if frame[3] == "relai_ui:stop")
        self.assertEqual(observations[stop - 2][0], 520)  # Two Compose rows precede UI Stop.
        self.assertEqual(observations[stop - 1][0], 530)
        tabs_pid = 2147483647 - 640
        row = b"RELAI_DEB_BROWSER_TABS_DISPATCH=" + str(tabs_pid).encode() + b" tools/call 00000000-0000-4000-8000-000000000640\n"
        tabs_frames = SMOKE["private_read_dispatches"](row + self.end)
        self.assertEqual(tabs_frames, [[tabs_pid, "tools/call", "00000000-0000-4000-8000-000000000640", "relai_browser:tabs"]])
        frames[stop + 1:stop + 1] = tabs_frames
        joined = observations[:stop - 1] + [(640, "tools/call", tabs_pid)] + observations[stop - 1:]
        full = {**receipt, "read_frames": frames}
        self.assertEqual(len(frames), 165 if pending else 164)
        old_wire = encode(receipt)
        self.assertTrue(json.loads(old_wire)[4].startswith("v8:"))
        line = encode(full)
        self.assertEqual(len(line), 4093 if pending else 4068)
        self.assertEqual(read(io.StringIO(line)), full)
        wire = json.loads(line)
        self.assertTrue(wire[4].startswith(f"v9:{len(frames):03d}:"))
        route_table = (*SMOKE["SUPERVISOR_ROUTES"], ("tools/call", "relai_browser:tabs"))
        self.assertEqual(len(route_table), 65)
        self.assertEqual(route_table[63], ("resources/read", "relai_read:default"))
        # Independent bit-string oracle over the full existing matrix. The
        # high-prefix ordinary PIDs and low-prefix Compose PIDs must survive.
        self.assertEqual([pid for pid, _, _, key in frames if key == "relai_compose:default"], [30014, 30052])
        expected = "11110000"
        for pid, method, key, binding in frames:
            uuid_bits = f"{uuid.UUID(key).int:0128b}"
            expected += (f"{pid & ((1 << 27) - 1):027b}" + uuid_bits[:48] + uuid_bits[52:64]
                         + uuid_bits[66:] + f"{route_table.index((method, binding)):07b}")
        expected += "0" * (-len(expected) % 8)
        raw = base64.b85decode(wire[4][7:])
        self.assertEqual("".join(f"{byte:08b}" for byte in raw), expected)
        self.assert_projected_v10_receipt(full, verify, joined, pending)
        self.assert_installed_push_receipt(full, verify, joined, pending)

        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.complete_actions):
            self.assertEqual(verify(joined, frames, withheld=True, pending_start=pending), [13, 27, 14, 15, 16, 23, 32])
            wrong = joined[:]
            wrong[stop - 1], wrong[stop] = wrong[stop], wrong[stop - 1]
            for sequence, dispatches in ((observations, frames), (wrong, frames), (joined, receipt["read_frames"])):
                with self.assertRaises(RuntimeError):
                    verify(sequence, dispatches, withheld=True, pending_start=pending)
        with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
            SMOKE["private_read_dispatches"](row + row + self.end)
        exact = {**full, "rust_bootstraps": full["rust_bootstraps"] * 10 ** (4096 - len(line))}
        exact_line = encode(exact)
        self.assertEqual(len(exact_line), 4096)
        self.assertEqual(read(io.StringIO(exact_line)), exact)
        with self.assertRaisesRegex(RuntimeError, "proof bound"):
            encode({**exact, "rust_bootstraps": 10 * exact["rust_bootstraps"]})
        with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded a forbidden line")):
            with self.assertRaisesRegex(RuntimeError, "at EOF"):
                read(io.StringIO(exact_line.replace(",", "0,", 1)))
            with self.assertRaisesRegex(RuntimeError, "Malformed supervisor frame sequence"):
                SMOKE["supervisor_binding_codec"]({"read_frames": "v9:166:" + wire[4][7:]}, decoding=True)
        if pending:
            extra = [2147483647 - 641, "tools/call", "00000000-0000-4000-8000-000000000641", "relai_read:default"]
            with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                encode({**full, "read_frames": [*frames, extra]})
            token = wire[4][7:]
            aliases = []
            for code in range(33, 127):
                candidate = token[:-1] + chr(code)
                try:
                    if candidate != token and base64.b85decode(candidate) == raw:
                        aliases.append(candidate)
                except ValueError:
                    pass
            self.assertTrue(aliases)
            with self.assertRaisesRegex(RuntimeError, "Noncanonical supervisor frame sequence"):
                SMOKE["supervisor_binding_codec"]({"read_frames": wire[4][:7] + aliases[0]}, decoding=True)
            wire[4] = wire[4][:7] + base64.b85encode(raw[:-1] + bytes([raw[-1] | 1])).decode("ascii")
            with self.assertRaisesRegex(RuntimeError, "Noncanonical supervisor frame padding"):
                read(io.StringIO(json.dumps(wire, separators=(",", ":")) + "\n"))

    def assert_installed_push_receipt(self, receipt, verify, observations, pending):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        index = next(i for i, (number, _, _) in enumerate(observations) if number == 481) + 1
        frames = receipt["read_frames"][:]
        frame_index = next(i for i, row in enumerate(frames)
                           if row[2] == "00000000-0000-4000-8000-000000000481") + 1
        pid = 2147483647 - 490
        row = b"RELAI_DEB_PUSH_DISPATCH=" + str(pid).encode() + b" tools/call 00000000-0000-4000-8000-000000000490\n"
        marker = SMOKE["private_read_dispatches"](row + self.end)
        self.assertEqual(marker, [[pid, "tools/call", "00000000-0000-4000-8000-000000000490", "relai_publish:push"]])
        frames[frame_index:frame_index] = marker
        expected = [*observations[:index], (490, "tools/call", pid), *observations[index:]]
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertEqual(len(line), 4042 if pending else 4018)
        self.assertEqual(len(frames), 166 if pending else 165)
        self.assertTrue(json.loads(line)[4].startswith(f"v10:{len(frames):03d}:"))
        self.assertEqual(read(io.StringIO(line)), proof)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.push_actions):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for bad_rows, bad_frames in (
                (observations, frames),
                (expected, receipt["read_frames"]),
                ([*expected[:index], (490, "tools/call", pid - 1), *expected[index + 1:]], frames),
                (expected, [*frames[:frame_index], [*marker[0][:3], "relai_publish:commit"], *frames[frame_index + 1:]]),
                # Push has five separately pinned guests, never two public dispatches.
                (expected, [*frames[:frame_index + 1], [pid - 1, "tools/call",
                            "00000000-0000-4000-8000-000000099490", "relai_exec:default"], *frames[frame_index + 1:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        # The embedded historical schedules predate the Batch coordinator.
        with mock.patch.dict(verify.__globals__, COORDINATED_PROBES={14: "relai_compose:default", 52: "relai_compose:default"}):
            self.assert_grouped_displays_receipt(proof, verify, expected, pending)
        for bad in (row + row, row.replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)

    def assert_grouped_displays_receipt(self, receipt, verify, observations, pending):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        frame_index = next(i for i, row in enumerate(receipt["read_frames"])
                           if row[2] == "00000000-0000-4000-8000-000000000530") + 1
        index = next(i for i, (number, _, _) in enumerate(observations) if number == 530) + 1
        new_rows = [(number, "tools/call", 2147483647 - number) for number in (660, 661)]
        lines = [f"RELAI_DEB_COMPUTER_DISPLAYS_DISPATCH={pid} tools/call 00000000-0000-4000-8000-{number:012d}\n".encode()
                 for number, _, pid in new_rows]
        extra = SMOKE["private_read_dispatches"](b"".join(lines) + self.end)
        self.assertEqual(extra, [[pid, "tools/call", f"00000000-0000-4000-8000-{number:012d}", "relai_computer:displays"]
                                 for number, _, pid in new_rows])
        frames = [*receipt["read_frames"][:frame_index], *extra, *receipt["read_frames"][frame_index:]]
        expected = [*observations[:index], *new_rows, *observations[index:]]
        self.assertEqual([n for n, _, _ in expected[index - 1:index + 3]], [530, 660, 661, 536])
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertEqual((len(frames), len(line.encode("ascii"))), (168, 4089) if pending else (167, 4065))
        self.assert_projected_v11_receipt(proof, pending)
        self.assert_handoff_receipt(proof, verify, expected, pending)
        self.assert_browser_navigate_receipt(proof, verify, expected, pending)
        self.assertEqual(read(io.StringIO(line)), proof)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.grouped_actions):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for bad_rows, bad_frames in (
                (observations, frames),
                (expected, receipt["read_frames"]),
                ([*expected[:index], *reversed(new_rows), *expected[index + 2:]], frames),
                (expected, [*frames[:frame_index], *reversed(extra), *frames[frame_index + 2:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        for bad in (b"".join([*lines, lines[0]]), lines[0].replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)

        self.assert_installed_network_receipt(proof, verify, expected, pending)

    def assert_installed_network_receipt(self, receipt, verify, observations, pending):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        position = next(i for i, row in enumerate(receipt["read_frames"]) if row[3] == "relai_ui:stop")
        index = next(i for i, row in enumerate(observations) if row[0] == 520)
        inserted = [(n, "tools/call", 2147483647 - n) for n in (630, 631)]
        lines = [f"RELAI_DEB_UI_NETWORK_DISPATCH={pid} tools/call 00000000-0000-4000-8000-{n:012d}\n".encode()
                 for n, _, pid in inserted]
        parse = SMOKE["private_read_dispatches"]
        captures = parse(b"".join(lines) + self.end)
        self.assertEqual(captures, [[pid, method, f"00000000-0000-4000-8000-{n:012d}", "relai_ui:network"]
                                    for n, method, pid in inserted])
        frames = [*receipt["read_frames"][:position], *captures, *receipt["read_frames"][position:]]
        joined = [*observations[:index], *inserted, *observations[index:]]
        self.assertEqual([n for n, _, _ in joined[index - 2:index + 4]], [632, 633, 630, 631, 520, 640])
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertEqual(len(frames), 170 if pending else 169)
        self.assertTrue(json.loads(line)[4].startswith(f"v11:{len(frames):03d}:"))
        self.assertLessEqual(len(line.encode("ascii")), 4096)
        decoded = read(io.StringIO(line))
        self.assertEqual(decoded, proof)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.network_actions):
            self.assertEqual(verify(joined, decoded["read_frames"], withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for bad_rows, bad_frames in (
                (observations, frames),
                (joined, receipt["read_frames"]),
                ([*joined[:index], *reversed(inserted), *joined[index + 2:]], frames),
                (joined, [*frames[:position], *reversed(captures), *frames[position + 2:]]),
                (joined, [*frames[:position], [19999, *captures[0][1:]], *frames[position + 1:]]),
                (joined, [*frames[:position], [*captures[0][:3], "relai_ui:console"], *frames[position + 1:]]),
                (joined, [*frames[:position], captures[0], *frames[position:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        for bad in (b"".join([*lines, lines[0]]), lines[0].replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                parse(bad + self.end)
        self.assert_browser_navigate_receipt(proof, verify, joined, pending, with_network=True)
        self.assert_installed_close_tab_receipt(proof, verify, joined, pending)

    def assert_browser_navigate_receipt(self, receipt, verify, observations, pending, *, with_network=False, with_close_tab=False):
        action = "relai_browser:navigate"
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        pid, key = 2147483647 - 680, "00000000-0000-4000-8000-000000000680"
        row = f"RELAI_DEB_BROWSER_NAVIGATE_DISPATCH={pid} tools/call {key}\n".encode()
        extra = SMOKE["private_read_dispatches"](row + self.end)
        self.assertEqual(extra, [[pid, "tools/call", key, action]])
        old = receipt["read_frames"]
        prior_binding, prior_probe = ("relai_browser:close_tab", 668) if with_close_tab else ("relai_browser:tabs", 640)
        i = next(index for index, frame in enumerate(old) if frame[3] == prior_binding) + 1
        j = next(index for index, probe in enumerate(observations) if probe[0] == prior_probe) + 1
        frames = old[:i] + extra + old[i:]
        expected = observations[:j] + [(680, "tools/call", pid)] + observations[j:]
        tail = [640, 668, 680, 530] if with_close_tab else [640, 680, 530]
        self.assertEqual([num for num, _, _ in expected[j + 2 - len(tail):j + 2]], tail)
        self.assertEqual(len(frames), (169 if pending else 168) + (2 if with_network else 0) + int(with_close_tab))
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertTrue(json.loads(line)[4].startswith("v11:"))
        self.assertEqual(read(io.StringIO(line)), proof)
        self.assertLessEqual(len(line), 4096)
        active = (self.all_browser_actions if with_close_tab else
                  self.network_and_navigate_actions if with_network else {**self.grouped_actions, 680: action})
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=active):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for probes, traces in (
                (observations, frames), (expected, old),
                (expected, frames[:i] + [[pid - 1, "tools/call", key, action]] + frames[i + 1:]),
                (expected, frames[:i] + [[pid, "tools/call", key, "relai_browser:tabs"]] + frames[i + 1:]),
                (expected, frames[:i - 1] + [frames[i], frames[i - 1]] + frames[i + 1:]),
                (expected + [(688, "tools/call", pid - 8)], frames),
                (expected + [(689, "tools/call", pid - 9)], frames),
            ):
                with self.assertRaises(RuntimeError):
                    verify(probes, traces, withheld=True, pending_start=pending)
        for invalid in (row + row, row.replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](invalid + self.end)
        if with_close_tab:
            self.assert_handoff_receipt(proof, verify, expected, pending, with_navigate=True)

    def assert_handoff_receipt(self, receipt, verify, observations, pending, *, with_navigate=False):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        before = 680 if with_navigate else 640
        frame_index = next(i for i, row in enumerate(receipt["read_frames"])
                           if row[2] == f"00000000-0000-4000-8000-{before:012d}") + 1
        index = next(i for i, (number, _, _) in enumerate(observations) if number == before) + 1
        pid = 2147483647 - 720
        row = b"RELAI_DEB_BROWSER_HANDOFF_DISPATCH=" + str(pid).encode() + b" tools/call 00000000-0000-4000-8000-000000000720\n"
        marker = SMOKE["private_read_dispatches"](row + self.end)
        self.assertEqual(marker, [[pid, "tools/call", "00000000-0000-4000-8000-000000000720", "relai_browser:handoff"]])
        frames = [*receipt["read_frames"][:frame_index], *marker, *receipt["read_frames"][frame_index:]]
        expected = [*observations[:index], (720, "tools/call", pid), *observations[index:]]
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertEqual(len(frames), (169 if pending else 168) + (4 if with_navigate else 0))
        self.assertLessEqual(len(line.encode("ascii")), 4096)
        self.assertTrue(json.loads(line)[4].startswith(f"v11:{len(frames):03d}:"))
        self.assertEqual(read(io.StringIO(line)), proof)
        if with_navigate:
            self.assert_browser_snapshot_receipt(proof, verify, expected, pending)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.combined_actions if with_navigate else self.handoff_actions):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for bad_rows, bad_frames in (
                (observations, frames),
                (expected, receipt["read_frames"]),
                ([*expected[:index], (720, "tools/call", pid - 1), *expected[index + 1:]], frames),
                (expected, [*frames[:frame_index], [*marker[0][:3], "relai_browser:tabs"], *frames[frame_index + 1:]]),
                ([*expected[:index - 1], expected[index], expected[index - 1], *expected[index + 1:]],
                 [*frames[:frame_index - 1], *marker, frames[frame_index - 1], *frames[frame_index + 1:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        for bad in (row + row, row.replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)
        if with_navigate:
            self.assert_installed_open_tab_receipt(proof, verify, expected, pending)

    def assert_combined_resume_receipt(self, receipt, verify, observations, pending):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        old = receipt["read_frames"]
        at = next(i for i, row in enumerate(old) if row[3] == "relai_browser:handoff") + 1
        pos = next(i for i, (probe, _, _) in enumerate(observations) if probe == 720) + 1
        pid, correlation = 2147483647 - 677, "00000000-0000-4000-8000-000000000677"
        trace = f"RELAI_DEB_BROWSER_RESUME_DISPATCH={pid} tools/call {correlation}\n".encode()
        marker = SMOKE["private_read_dispatches"](trace + self.end)
        self.assertEqual(marker, [[pid, "tools/call", correlation, "relai_browser:resume"]])
        frames = [*old[:at], *marker, *old[at:]]
        expected = [*observations[:pos], (677, "tools/call", pid), *observations[pos:]]
        self.assertEqual([probe for probe, _, _ in expected[pos - 8:pos + 1]],
                         [645, 640, 710, 711, 668, 654, 680, 720, 677])
        self.assertEqual(len(frames), 178 if pending else 177)
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertTrue(json.loads(line)[4].startswith(f"v12:{len(frames):03d}:"))
        self.assertLessEqual(len(line.encode("ascii")), 4096)
        self.assertEqual(read(io.StringIO(line)), proof)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.resume_actions):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for rejected, captures in (
                (observations, frames), (expected, old),
                ([*expected[:pos], (677, "tools/call", pid - 1), *expected[pos + 1:]], frames),
                ([*expected[:pos], (679, "tools/call", pid), *expected[pos + 1:]], frames),
                (expected, [*frames[:at], [pid, "tools/call", correlation, "relai_browser:handoff"], *frames[at + 1:]]),
                ([*expected[:pos - 1], expected[pos], expected[pos - 1], *expected[pos + 1:]],
                 [*frames[:at - 1], frames[at], frames[at - 1], *frames[at + 1:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(rejected, captures, withheld=True, pending_start=pending)

    def assert_installed_close_tab_receipt(self, receipt, verify, observations, pending):
        # A real Close Tab is a distinct tools/call immediately following
        # the observed Tabs inventory in this matrix. Neither denial is a row.
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        index = next(i for i, (number, _, _) in enumerate(observations) if number == 640) + 1
        frames = receipt["read_frames"][:]
        at = next(i for i, row in enumerate(frames) if row[2] == "00000000-0000-4000-8000-000000000640") + 1
        pid, key = 2147483647 - 668, "00000000-0000-4000-8000-000000000668"
        line = f"RELAI_DEB_BROWSER_CLOSE_TAB_DISPATCH={pid} tools/call {key}\n".encode()
        marker = SMOKE["private_read_dispatches"](line + self.end)
        self.assertEqual(marker, [[pid, "tools/call", key, "relai_browser:close_tab"]])
        frames[at:at] = marker
        expected = [*observations[:index], (668, "tools/call", pid), *observations[index:]]
        proof = {**receipt, "read_frames": frames}
        encoded = encode(proof)
        self.assertEqual(len(frames), 171 if pending else 170)
        self.assertTrue(json.loads(encoded)[4].startswith(f"v11:{len(frames):03d}:"))
        self.assertLessEqual(len(encoded.encode("ascii")), 4096)
        decoded = read(io.StringIO(encoded))
        self.assertEqual(decoded, proof)
        actions = self.close_tab_actions
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=actions):
            self.assertEqual(verify(expected, decoded["read_frames"], withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            swapped = [*expected[:index - 1], expected[index], expected[index - 1], *expected[index + 1:]]
            for bad_rows, bad_frames in (
                (observations, frames), (expected, receipt["read_frames"]), (observations, receipt["read_frames"]),
                ([*expected[:index], (668, "tools/call", pid - 1), *expected[index + 1:]], frames),
                ([*expected[:index], (670, "tools/call", pid), *expected[index + 1:]], frames),
                (swapped, [*frames[:at - 1], frames[at], frames[at - 1], *frames[at + 1:]]),
                (expected, [*frames[:at], [pid, "tools/call", key, "relai_browser:tabs"], *frames[at + 1:]]),
                (expected, [*frames[:at], [pid, "tools/call", frames[at - 1][2], marker[0][3]], *frames[at + 1:]]),
                (expected, [*frames[:at], [pid, "resources/read", key, marker[0][3]], *frames[at + 1:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        for bad in (line + line, line.replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)
        self.assert_browser_navigate_receipt(proof, verify, expected, pending, with_network=True, with_close_tab=True)

    def assert_browser_snapshot_receipt(self, receipt, verify, observations, pending):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        frame_index = next(i for i, row in enumerate(receipt["read_frames"])
                           if row[2] == "00000000-0000-4000-8000-000000000640") + 1
        index = next(i for i, (number, _, _) in enumerate(observations) if number == 640) + 1
        new_rows = [(number, "tools/call", 2147483647 - number) for number in (710, 711)]
        lines = [f"RELAI_DEB_BROWSER_SNAPSHOT_DISPATCH={pid} tools/call 00000000-0000-4000-8000-{number:012d}\n".encode()
                 for number, _, pid in new_rows]
        extra = SMOKE["private_read_dispatches"](b"".join(lines) + self.end)
        self.assertEqual(extra, [[pid, "tools/call", f"00000000-0000-4000-8000-{number:012d}", "relai_browser:snapshot"]
                                 for number, _, pid in new_rows])
        frames = [*receipt["read_frames"][:frame_index], *extra, *receipt["read_frames"][frame_index:]]
        expected = [*observations[:index], *new_rows, *observations[index:]]
        self.assertEqual([n for n, _, _ in expected[index-1:index+5]], [640, 710, 711, 668, 680, 720])
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertEqual(len(frames), 175 if pending else 174)
        self.assertLessEqual(len(line.encode("ascii")), 4096)
        self.assertTrue(json.loads(line)[4].startswith(f"v12:{len(frames):03d}:"))
        self.assertEqual(read(io.StringIO(line)), proof)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.browser_snapshot_actions):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for bad_rows, bad_frames in (
                (observations, frames),
                (expected, receipt["read_frames"]),
                ([*expected[:index], *reversed(new_rows), *expected[index + 2:]], frames),
                (expected, [*frames[:frame_index], *reversed(extra), *frames[frame_index + 2:]]),
                (expected, [*frames[:frame_index], [*extra[0][:3], "relai_ui:snapshot"], *frames[frame_index + 1:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        for bad in (b"".join([*lines, lines[0]]), lines[0].replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)

        self.assert_installed_open_tab_receipt(proof, verify, expected, pending, with_snapshot=True)

    def assert_installed_open_tab_receipt(self, receipt, verify, observations, pending, *, with_snapshot=False):
        # One receipt for the redirected right tab before inventory, and
        # one for the protected later Navigate/Handoff tab after Close Tab.
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        parse = SMOKE["private_read_dispatches"]
        expected, frames = list(observations), receipt["read_frames"][:]
        rows = []
        action = "relai_browser:open_tab"
        for probe, following in ((645, 640), (654, 680)):
            key = f"00000000-0000-4000-8000-{probe:012d}"
            pid = 2147483647 - probe
            line = f"RELAI_DEB_BROWSER_OPEN_TAB_DISPATCH={pid} tools/call {key}\n".encode()
            (frame,) = parse(line + self.end)
            self.assertEqual(frame, [pid, "tools/call", key, action])
            probe_at = next(i for i, (number, _, _) in enumerate(expected) if number == following)
            frame_at = next(i for i, row in enumerate(frames)
                            if row[2] == f"00000000-0000-4000-8000-{following:012d}")
            expected.insert(probe_at, (probe, "tools/call", pid))
            frames.insert(frame_at, frame)
            rows.append((probe_at, frame_at, line))
        schedule = [645, 640, *([710, 711] if with_snapshot else []), 668, 654, 680, 720]
        self.assertEqual([n for n, _, _ in expected if n in set(schedule)], schedule)
        proof = {**receipt, "read_frames": frames}
        encoded = encode(proof)
        self.assertEqual(len(frames), (175 if pending else 174) + 2 * int(with_snapshot))
        self.assertTrue(json.loads(encoded)[4].startswith(f"v12:{len(frames):03d}:"))
        self.assertLessEqual(len(encoded.encode("ascii")), 4096)
        decoded = read(io.StringIO(encoded))
        self.assertEqual(decoded, proof)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.joined_browser_actions if with_snapshot else self.open_tab_actions):
            self.assertEqual(verify(expected, decoded["read_frames"], withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for at, trace_at, _ in rows:
                probe, method, pid = expected[at]
                frame = frames[trace_at]
                for bad_rows, bad_frames in (
                    (expected[:at] + expected[at + 1:], frames),
                    (expected, frames[:trace_at] + frames[trace_at + 1:]),
                    (expected[:at] + [(probe, method, pid - 1)] + expected[at + 1:], frames),
                    (expected[:at] + [(666, method, pid)] + expected[at + 1:], frames),
                    (expected[:at] + [(667, method, pid)] + expected[at + 1:], frames),
                    (expected, frames[:trace_at] + [[*frame[:3], "relai_browser:tabs"]] + frames[trace_at + 1:]),
                    (expected, frames[:trace_at] + [[pid, "resources/read", *frame[2:]]] + frames[trace_at + 1:]),
                    (expected, frames[:trace_at] + [[pid, method, frames[trace_at + 1][2], action]] + frames[trace_at + 1:]),
                    (expected[:at] + [expected[at + 1], expected[at]] + expected[at + 2:],
                     frames[:trace_at] + [frames[trace_at + 1], frame] + frames[trace_at + 2:]),
                ):
                    with self.assertRaises(RuntimeError):
                        verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        first, second = (row[2] for row in rows)
        for malformed in (first + second + first, first.replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                parse(malformed + self.end)

        if with_snapshot:
            self.assert_combined_resume_receipt(proof, verify, expected, pending)
            self.assert_browser_stop_receipt(proof, verify, expected, pending)
            self.assert_joined_resume_stop_receipt(proof, verify, expected, pending)
            self.assert_browser_start_receipt(proof, verify, expected, pending)

    def assert_browser_stop_receipt(self, receipt, verify, observations, pending):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        index = next(i for i, (number, _, _) in enumerate(observations) if number == 720) + 1
        frame_index = next(i for i, row in enumerate(receipt["read_frames"])
                           if row[2] == "00000000-0000-4000-8000-000000000720") + 1
        pid = 2147483647 - 646
        row = b"RELAI_DEB_BROWSER_STOP_DISPATCH=" + str(pid).encode() + b" tools/call 00000000-0000-4000-8000-000000000646\n"
        marker = SMOKE["private_read_dispatches"](row + self.end)
        self.assertEqual(marker, [[pid, "tools/call", "00000000-0000-4000-8000-000000000646", "relai_browser:stop"]])
        frames = [*receipt["read_frames"][:frame_index], *marker, *receipt["read_frames"][frame_index:]]
        expected = [*observations[:index], (646, "tools/call", pid), *observations[index:]]
        self.assertEqual([n for n, _, _ in expected[index - 1:index + 2]], [720, 646, 530])
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertEqual(len(frames), 178 if pending else 177)
        self.assertLessEqual(len(line.encode("ascii")), 4096)
        self.assertTrue(json.loads(line)[4].startswith(f"v12:{len(frames):03d}:"))
        self.assertEqual(read(io.StringIO(line)), proof)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.stop_actions):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for bad_rows, bad_frames in (
                (observations, frames),
                (expected, receipt["read_frames"]),
                ([*expected[:index], (646, "tools/call", pid - 1), *expected[index + 1:]], frames),
                (expected, [*frames[:frame_index], [*marker[0][:3], "relai_ui:stop"], *frames[frame_index + 1:]]),
                ([*expected[:index - 1], expected[index], expected[index - 1], *expected[index + 1:]], frames),
                (expected, [*frames[:frame_index], *marker, *frames[frame_index:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
            for refused in (647, 648):
                with self.assertRaises(RuntimeError):
                    verify([*expected[:index], (refused, "tools/call", pid), *expected[index + 1:]],
                           frames, withheld=True, pending_start=pending)
        for bad in (row + row, row.replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)

    def assert_joined_resume_stop_receipt(self, receipt, verify, observations, pending):
        # The shared live browser stays held after Handoff, is explicitly
        # resumed, passes the stock same-tab inert Interact and denial witnesses,
        # then is stopped. Only the two selected successes extend the matrix.
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        expected, frames = list(observations), list(receipt["read_frames"])
        index = next(i for i, row in enumerate(expected) if row[0] == 720) + 1
        frame_index = next(i for i, row in enumerate(frames) if row[3] == "relai_browser:handoff") + 1
        new_rows = []
        new_frames = []
        for probe, action in ((677, "resume"), (646, "stop")):
            pid = 2147483647 - probe
            key = f"00000000-0000-4000-8000-{probe:012d}"
            marker = f"RELAI_DEB_BROWSER_{action.upper()}_DISPATCH={pid} tools/call {key}\n".encode()
            trace = SMOKE["private_read_dispatches"](marker + self.end)
            self.assertEqual(trace, [[pid, "tools/call", key, "relai_browser:" + action]])
            new_rows.append((probe, "tools/call", pid))
            new_frames.extend(trace)
        expected[index:index] = new_rows
        frames[frame_index:frame_index] = new_frames
        self.assertEqual([number for number, _, _ in expected[index - 1:index + 3]], [720, 677, 646, 530])
        self.assertEqual(len(frames), 179 if pending else 178)
        proof = {**receipt, "read_frames": frames}
        encoded = encode(proof)
        self.assertTrue(json.loads(encoded)[4].startswith(f"v12:{len(frames):03d}:"))
        self.assertLessEqual(len(encoded.encode("ascii")), 4096)
        self.assertEqual(read(io.StringIO(encoded)), proof)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.joined_resume_stop_actions):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for mutated_rows, mutated_frames in (
                (expected[:index] + expected[index + 1:], frames),
                (expected[:index + 1] + expected[index + 2:], frames),
                (expected, frames[:frame_index] + frames[frame_index + 1:]),
                (expected, frames[:frame_index + 1] + frames[frame_index + 2:]),
                (expected[:index] + new_rows[::-1] + expected[index + 2:],
                 frames[:frame_index] + new_frames[::-1] + frames[frame_index + 2:]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(mutated_rows, mutated_frames, withheld=True, pending_start=pending)

        self.assert_installed_upload_receipt(proof, verify, expected, pending)

    def assert_installed_upload_receipt(self, proof, verify, observations, pending, *, with_start=False, with_download=False):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        frames = proof["read_frames"][:]
        predecessor = 770 if with_download else 677
        predecessor_binding = "relai_browser:download" if with_download else "relai_browser:resume"
        index = next(i for i, row in enumerate(observations) if row[0] == predecessor) + 1
        frame_index = next(i for i, row in enumerate(frames) if row[3] == predecessor_binding) + 1
        pid = 2147483647 - 760
        marker = f"RELAI_DEB_BROWSER_UPLOAD_DISPATCH={pid} tools/call 00000000-0000-4000-8000-000000000760\n".encode()
        trace = SMOKE["private_read_dispatches"](marker + self.end)
        self.assertEqual(trace, [[pid, "tools/call", "00000000-0000-4000-8000-000000000760", "relai_browser:upload"]])
        expected = [*observations[:index], (760, "tools/call", pid), *observations[index:]]
        joined = [*frames[:frame_index], *trace, *frames[frame_index:]]
        self.assertEqual([n for n, _, _ in expected[index - 1:index + 2]], [predecessor, 760, 646])
        self.assertEqual(len(joined), (180 if pending else 179) + 4 * with_start + with_download)
        receipt = {**proof, "read_frames": joined}
        line = encode(receipt)
        if with_download:
            self.assertEqual((len(joined), len(line.encode("ascii"))), (185, 4078) if pending else (184, 4057))
            self.assertTrue(json.loads(line)[4].startswith(f"v12:{len(joined):03d}:"))
        self.assertLessEqual(len(line.encode("ascii")), 4096)
        self.assertEqual(read(io.StringIO(line)), receipt)
        enrolled = (self.start_download_upload_actions if with_download else
                    self.start_and_upload_actions if with_start else self.upload_actions)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=enrolled):
            self.assertEqual(verify(expected, joined, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for rows, wire in ((observations, joined), (expected, frames),
                               ([*expected, (768, "tools/call", pid+1)], joined),
                               ([*expected, (769, "tools/call", pid+1)], joined),
                               (expected, [*joined[:frame_index], [pid - 1, *trace[0][1:]], *joined[frame_index + 1:]]),
                               (expected, [*joined[:frame_index], [*trace[0][:3], "relai_browser:download"], *joined[frame_index + 1:]])):
                with self.assertRaises(RuntimeError):
                    verify(rows, wire, withheld=True, pending_start=pending)

    def test_browser_upload_denials_have_no_assignment_or_file_metadata(self):
        check = SMOKE["require_withheld_reply"]
        for probe, (kind, code) in SMOKE["BROWSER_UPLOAD_DENIALS"].items():
            refusal = {"ok": False, "errorCode": code}
            check({"result": {"isError": True, "structuredContent": refusal}}, kind, probe_id=probe)
            for bad in ({"path": "private"}, {"ino": "1"}, {"interaction": "upload"}, {"bytes": 7}, {"ok": True}):
                with self.assertRaises(RuntimeError):
                    check({"result": {"isError": True, "structuredContent": {**refusal, **bad}}}, kind, probe_id=probe)

    def assert_browser_screenshot_receipt(self, receipt, verify, observations, pending):
        # Keep every Batch/Start/Download/Upload row; each Screenshot success adds its own ordered child.
        encode, read, codec = (SMOKE[key] for key in (
            "encode_supervisor_receipt", "read_supervisor_receipt", "supervisor_binding_codec"))
        index = next(i for i, (n, _, _) in enumerate(observations) if n == 640) + 1
        frame_index = next(i for i, row in enumerate(receipt["read_frames"]) if row[3] == "relai_browser:tabs") + 1
        rows = [(n, "tools/call", 2147483647 - n) for n in (690, 691)]
        lines = [f"RELAI_DEB_BROWSER_SCREENSHOT_DISPATCH={pid} tools/call 00000000-0000-4000-8000-{n:012d}\n".encode()
                 for n, _, pid in rows]
        extra = SMOKE["private_read_dispatches"](b"".join(lines) + self.end)
        self.assertEqual(extra, [[pid, "tools/call", f"00000000-0000-4000-8000-{n:012d}", "relai_browser:screenshot"]
                                 for n, _, pid in rows])
        frames = [*receipt["read_frames"][:frame_index], *extra, *receipt["read_frames"][frame_index:]]
        expected = [*observations[:index], *rows, *observations[index:]]
        schedule = [700, 701, 703, 644, 645, 640, 690, 691, 710, 711, 668, 654, 680, 720, 677, 770,
                    760, 646, 530, 660, 661, 780]
        self.assertEqual([n for n, _, _ in expected if n in schedule], schedule)
        proof = {**receipt, "read_frames": frames}
        def assert_wire(candidate, withheld):
            line = encode(candidate)
            size = len(line.encode("ascii"))
            count = 188 + int(pending) - (0 if withheld else 3)
            self.assertEqual(len(candidate["read_frames"]), count)
            self.assertLess(size, 4096)
            self.assertEqual(read(io.BytesIO(line.encode("ascii"))), candidate)
            old = json.loads(line)
            if count > SMOKE["SUPERVISOR_V12_MAX_ROWS"]:
                dense = True
                with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                    codec(candidate, decoding=False, v12_wire=True)
            else:
                old[4] = codec(candidate, decoding=False, v12_wire=True)["read_frames"]
                v12 = json.dumps(old, separators=(",", ":")) + "\n"
                dense = len(v12.encode("ascii")) > 4096
                if dense:
                    with self.assertRaisesRegex(RuntimeError, "at EOF"):
                        read(io.BytesIO(v12.encode("ascii")))
                else:
                    self.assertEqual(line, v12)
            self.assertTrue(json.loads(line)[4].startswith(f"v{13 if dense else 12}:{count:03d}:"))
            boundary = {**candidate, "rust_bootstraps": candidate["rust_bootstraps"] * 10 ** (4096 - size)}
            exact = encode(boundary).encode("ascii")
            self.assertEqual(len(exact), 4096)
            self.assertEqual(read(io.BytesIO(exact)), boundary)
            with self.assertRaisesRegex(RuntimeError, "at EOF"):
                read(io.BytesIO(exact[:-1] + b"x\n"))
            if dense:
                with self.assertRaisesRegex(RuntimeError, "proof bound"):
                    encode({**boundary, "rust_bootstraps": boundary["rust_bootstraps"] * 10})
        assert_wire(proof, True)
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.screenshot_actions,
                             COORDINATED_PROBES=SMOKE["COORDINATED_PROBES"]):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            # Start's pending retrieval (#104) either adds one row or is
            # absent. Independently, pending Exec moves the existing #101,
            # preserving physical receipt + request identity in both modes.
            exec_rows, exec_frames = list(expected), list(frames)
            result = next(row for row in expected if row[0] == 101)
            cursor = next(row for row in expected if row[0] == 27)
            result_frame = next(row for row in frames if row[0] == result[2])
            cursor_frame = next(row for row in frames if row[0] == cursor[2])
            exec_rows.remove(result)
            exec_rows.insert(exec_rows.index(cursor), result)
            exec_frames.remove(result_frame)
            exec_frames.insert(exec_frames.index(cursor_frame), result_frame)
            exec_proof = {**proof, "read_frames": exec_frames}
            assert_wire(exec_proof, True)
            self.assertEqual(verify(exec_rows, exec_frames, withheld=True, pending_start=pending, pending_exec=True),
                             [13, 27, 14, 15, 16, 23, 32])
            with self.assertRaises(RuntimeError):
                verify(exec_rows, frames, withheld=True, pending_start=pending, pending_exec=True)
            for pending_exec, observed, wire in ((False, expected, frames), (True, exec_rows, exec_frames)):
                masked_only = {row[2] for row in observed if row[0] in (17, 23, 140)}
                clean_rows = [row for row in observed if row[0] not in (17, 23, 140)]
                clean_wire = [row for row in wire if row[0] not in masked_only]
                assert_wire({**proof, "read_frames": clean_wire}, False)
                self.assertEqual(verify(clean_rows, clean_wire, withheld=False, pending_start=pending,
                                        pending_exec=pending_exec), [13, 27, 14, 15, 16, 32])
            for probe in (647, 648, 709, 778, 779, 678, 679, 681, 683, 696, 697, 698, 699, 723, 726, 727, 766, 767, 768, 769):
                with self.assertRaises(RuntimeError):
                    verify([*expected, (probe, "tools/call", 144)], frames, withheld=True, pending_start=pending)
            for bad_rows, bad_frames in (
                (observations, frames),
                (expected, receipt["read_frames"]),
                (expected[:index] + expected[index + 1:], frames),
                (expected[:index + 1] + expected[index + 2:], frames),
                (expected, frames[:frame_index] + frames[frame_index + 1:]),
                (expected, frames[:frame_index + 1] + frames[frame_index + 2:]),
                (expected, frames[:frame_index] + extra + frames[frame_index:]),
                ([*expected[:index], *reversed(rows), *expected[index + 2:]], frames),
                (expected, [*frames[:frame_index], *reversed(extra), *frames[frame_index + 2:]]),
                (expected, [*frames[:frame_index], [144, *extra[0][1:]], *frames[frame_index + 1:]]),
                (expected, [*frames[:frame_index], [*extra[0][:3], "relai_browser:tabs"], *frames[frame_index + 1:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        for bad in (b"".join([*lines, lines[0]]), lines[0].replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)

        self.assert_browser_interact_receipt(proof, verify, expected, pending)

    def assert_browser_interact_receipt(self, screenshot_proof, verify, observations, pending):
        # Keep every historical physical witness, including #640, and insert
        # only two real Interact requests and the second independent Tabs call.
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        grouped = SMOKE["COORDINATED_PROBES"]
        calls, cursor = [], 0
        for observation in observations:
            count = 1 + (observation[0] in grouped)
            calls.append((observation, screenshot_proof["read_frames"][cursor:cursor + count]))
            cursor += count
        self.assertEqual(cursor, len(screenshot_proof["read_frames"]))
        before = calls.pop(next(i for i, (call, _) in enumerate(calls) if call[0] == 640))
        added, lines = [], []
        for n, short, route in ((766, "INTERACT", "interact"), (767, "INTERACT", "interact"), (727, "TABS", "tabs")):
            pid = 2147483647 - n
            key = f"00000000-0000-4000-8000-{n:012d}"
            line = f"RELAI_DEB_BROWSER_{short}_DISPATCH={pid} tools/call {key}\n".encode()
            lines.append(line)
            frame = SMOKE["private_read_dispatches"](line + self.end)
            self.assertEqual(frame, [[pid, "tools/call", key, "relai_browser:" + route]])
            added.append(((n, "tools/call", pid), frame))
        after_upload = next(i for i, (call, _) in enumerate(calls) if call[0] == 760) + 1
        calls[after_upload:after_upload] = [*added[:2], before, added[-1]]
        self.assertEqual([row[0] for row, _ in calls[after_upload - 1:after_upload + 5]], [760, 766, 767, 640, 727, 646])
        self.assertEqual(sorted(row[0] for row, _ in calls), sorted([*(row[0] for row in observations), 766, 767, 727]))
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.interact_actions,
                             COORDINATED_PROBES=grouped):
            for withheld in (False, True):
                for pending_exec in (False, True):
                    schedule = [call for call in calls if withheld or call[0][0] not in (17, 23, 140)]
                    if pending_exec:
                        early = schedule.pop(next(i for i, (row, _) in enumerate(schedule) if row[0] == 101))
                        schedule.insert(next(i for i, (row, _) in enumerate(schedule) if row[0] == 27), early)
                    rows = [row for row, _ in schedule]
                    frames = [frame for _, trace in schedule for frame in trace]
                    proof = {**screenshot_proof, "read_frames": frames}
                    wire = encode(proof)
                    self.assertEqual(len(frames), (191 if withheld else 188) + int(pending))
                    self.assertEqual(len({frame[0] for frame in frames}), len(frames))
                    self.assertEqual(len({frame[2] for frame in frames}), len(frames))
                    # The full historic fixture stresses 31-bit PIDs and
                    # unsigned counters. Preserve the cap for both real pending
                    # conditions rather than relying on a smaller sample.
                    sizes = ((3998, 4003), (4020, 4025), (4063, 4067), (4085, 4090))
                    self.assertEqual(len(wire.encode("ascii")), sizes[2 * withheld + pending][pending_exec])
                    self.assertLessEqual(len(wire.encode("ascii")), 4096)
                    self.assertEqual(read(io.BytesIO(wire.encode("ascii"))), proof)
                    self.assertEqual(verify(rows, frames, withheld=withheld, pending_start=pending, pending_exec=pending_exec),
                                     [13, 27, 14, 15, 16] + ([23] if withheld else []) + [32])
                    knobs = dict(withheld=withheld, pending_start=pending, pending_exec=pending_exec)
                    for denied in (*SMOKE["BROWSER_INTERACT_DENIALS"], 696):
                        with self.assertRaises(RuntimeError):
                            verify([*rows, (denied, "tools/call", 144)], frames, **knobs)
                    at = next(i for i, frame in enumerate(frames) if frame[3] == "relai_browser:interact")
                    first, second = frames[at:at+2]
                    for wrong in ([second, first], [first, first],
                                  [[first[0], "resources/read", *first[2:]], second],
                                  [[*first[:3], "relai_browser:upload"], second]):
                        with self.assertRaises(RuntimeError):
                            verify(rows, [*frames[:at], *wrong, *frames[at+2:]], **knobs)
        log = b"".join(lines)
        self.assertEqual(len(SMOKE["private_read_dispatches"](log + self.end)), 3)
        for bad in (log + lines[0], log.replace(b"tools/call", b"resources/read", 1)):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)

    def test_browser_interact_tabs_witness_ignores_only_invocation_timeline(self):
        witness = SMOKE["browser_tabs_witness_state"]
        before = {"ok": True, "workspace": "RelAI", "work_id": "work", "sessionId": "session",
                  "activeTabId": "right", "profile": "ephemeral", "count": 2,
                  "timeline": {"lastProgressAt": "2026-12-18T04:04:00Z"}, "tabs": [
                      {"tabId": "left", "active": False, "url": "http://127.0.0.1/first",
                       "title": "First", "createdAt": "2026-12-18T04:03:00Z"},
                      {"tabId": "right", "active": True, "url": "http://127.0.0.1/next?[redacted]",
                       "title": "Fixture clicks 1", "frames": [{"index": 0, "name": "fixture"}]},
                  ]}
        after = copy.deepcopy(before)
        after["timeline"] = {"lastProgressAt": "2026-12-18T04:04:04Z"}
        self.assertNotEqual(before, after)
        self.assertEqual(witness(before), witness(after))
        for path, value in [(("work_id",), "other"), (("sessionId",), "other"), (("activeTabId",), "left"),
                            (("handoff",), {"active": True}), (("tabs",), list(reversed(after["tabs"]))),
                            (("tabs", 1, "tabId"), "different"), (("tabs", 1, "title"), "Fixture clicks 2"),
                            (("tabs", 1, "url"), "http://127.0.0.1/other"),
                            (("tabs", 0, "createdAt"), "2026-12-18T04:04:01Z"),
                            (("tabs", 1, "frames", 0, "name"), "different")]:
            with self.subTest(path=path):
                changed = copy.deepcopy(after)
                node = changed
                for part in path[:-1]:
                    node = node[part]
                node[path[-1]] = value
                self.assertNotEqual(witness(before), witness(changed))

    def test_browser_interact_denials_never_reveal_page_or_claim_effect(self):
        check = SMOKE["require_withheld_reply"]
        for probe, (kind, code) in SMOKE["BROWSER_INTERACT_DENIALS"].items():
            def reply(**extra):
                return {"result": {"isError": True, "structuredContent": {"ok": False, "errorCode": code, **extra}}}
            check(reply(), kind, probe_id=probe)
            with self.assertRaisesRegex(RuntimeError, "disclosed page"):
                check(reply(errorCode="WRONG"), kind, probe_id=probe)
            with self.assertRaisesRegex(RuntimeError, "disclosed page"):
                check(reply(), kind, probe_id=696)
            for field in ("title", "target", "input", "state", "handoff", "activeTabId", "sessionId", "timeoutMs"):
                with self.assertRaisesRegex(RuntimeError, "disclosed page"):
                    check(reply(**{field: "private"}), kind, probe_id=probe)

    def test_browser_stop_denials_have_no_success_or_session_fields(self):
        check = SMOKE["require_withheld_reply"]
        for kind, code, probe in (("browser-stop-task", "BROWSER_SESSION_TASK_MISMATCH", 647),
                                  ("browser-stop", "NATIVE_ACTION_UNAVAILABLE", 648)):
            value = {"ok": False, "errorCode": code}
            reply = {"result": {"isError": True, "structuredContent": value}}
            check(reply, kind, probe_id=probe)
            with self.assertRaises(RuntimeError):
                check(reply, kind, probe_id=648 if probe == 647 else 647)
            for bad in ({"errorCode": "UNEXPECTED"}, {"ok": True}, {"sessionId": "denied"},
                        {"status": "stopped"}, {"closeFailed": True}, {"tabs": []}, {"profile": "ephemeral"}):
                with self.assertRaises(RuntimeError):
                    check({"result": {"isError": True, "structuredContent": {**value, **bad}}}, kind, probe_id=probe)



    def assert_browser_start_receipt(self, receipt, verify, observations, pending):
        # Retain Network and Close independently. The two persistent Start
        # callbacks and the independent ephemeral setup each have their own PID.
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        index = next(i for i, (n, _, _) in enumerate(observations) if n == 645)
        frame_index = next(i for i, row in enumerate(receipt["read_frames"]) if row[2] == "00000000-0000-4000-8000-000000000645")
        rows = [(n, "tools/call", 2147483647 - n) for n in (700, 701, 703, 644)]
        lines = [f"RELAI_DEB_BROWSER_{'STOP' if n == 703 else 'START'}_DISPATCH={pid} tools/call 00000000-0000-4000-8000-{n:012d}\n".encode()
                 for n, _, pid in rows]
        extra = SMOKE["private_read_dispatches"](b"".join(lines) + self.end)
        self.assertEqual(extra, [[pid, "tools/call", f"00000000-0000-4000-8000-{n:012d}", "relai_browser:stop" if n == 703 else "relai_browser:start"]
                                 for n, _, pid in rows])
        frames = [*receipt["read_frames"][:frame_index], *extra, *receipt["read_frames"][frame_index:]]
        expected = [*observations[:index], *rows, *observations[index:]]
        self.assertEqual([n for n, _, _ in expected[index - 2:index + 12]],
                         [631, 520, 700, 701, 703, 644, 645, 640, 710, 711, 668, 654, 680, 720])

        stop_index = next(i for i, row in enumerate(expected) if row[0] == 720) + 1
        stop_frame = next(i for i, row in enumerate(frames) if row[3] == "relai_browser:handoff") + 1
        for number, action in ((677, "resume"), (646, "stop")):
            pid = 2147483647 - number
            correlation = f"00000000-0000-4000-8000-{number:012d}"
            trace = f"RELAI_DEB_BROWSER_{action.upper()}_DISPATCH={pid} tools/call {correlation}\n".encode()
            marker = SMOKE["private_read_dispatches"](trace + self.end)
            self.assertEqual(marker, [[pid, "tools/call", correlation, "relai_browser:" + action]])
            frames.insert(stop_frame, marker[0])
            expected.insert(stop_index, (number, "tools/call", pid))
            stop_frame += 1
            stop_index += 1
        self.assertEqual([number for number, _, _ in expected[stop_index - 3:stop_index + 1]], [720, 677, 646, 530])
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertEqual((len(frames), len(line.encode("ascii"))), (183, 4034) if pending else (182, 4013))
        self.assertTrue(json.loads(line)[4].startswith(f"v12:{len(frames):03d}:"))
        self.assertLessEqual(len(line.encode("ascii")), 4096)
        self.assertEqual(read(io.StringIO(line)), proof)
        self.assert_next_dense_receipt(proof, pending)
        boundary = {**proof, "rust_bootstraps": proof["rust_bootstraps"] * 10 ** (4096 - len(line))}
        exact = encode(boundary)
        self.assertEqual(len(exact.encode("ascii")), 4096)
        self.assertEqual(read(io.StringIO(exact)), boundary)
        with self.assertRaises(RuntimeError):
            read(io.StringIO(exact.rstrip("\n") + "x\n"))
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.start_actions):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for bad_rows, bad_frames in (
                ([*expected, (709, "tools/call", 144)], frames),
                ([*expected[:index], *reversed(rows), *expected[index + 4:]], frames),
                (expected, [*frames[:frame_index], *reversed(extra), *frames[frame_index + 4:]]),
                (expected, [*frames[:frame_index], [144, *extra[0][1:]], *frames[frame_index + 1:]]),
                (expected, [*frames[:frame_index], [*extra[0][:3], "relai_browser:tabs"], *frames[frame_index + 1:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        self.assert_installed_upload_receipt(proof, verify, expected, pending, with_start=True)
        for bad in (b"".join([*lines, lines[0]]), lines[0].replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)
        self.assert_browser_download_receipt(proof, verify, expected, pending)

    def assert_browser_download_receipt(self, receipt, verify, observations, pending):
        # Keep every installed V12 predecessor. Join the one
        # Download dispatch to its own PID after Resume and before Stop. Refusals have none.
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        index = next(i for i, (n, _, _) in enumerate(observations) if n == 677) + 1
        frame_index = next(i for i, row in enumerate(receipt["read_frames"]) if row[3] == "relai_browser:resume") + 1
        rows = [(n, "tools/call", 2147483647 - n) for n in (770,)]
        lines = [f"RELAI_DEB_BROWSER_DOWNLOAD_DISPATCH={pid} tools/call 00000000-0000-4000-8000-{n:012d}\n".encode()
                 for n, _, pid in rows]
        extra = SMOKE["private_read_dispatches"](b"".join(lines) + self.end)
        self.assertEqual(extra, [[pid, "tools/call", f"00000000-0000-4000-8000-{n:012d}", "relai_browser:download"]
                                 for n, _, pid in rows])
        frames = [*receipt["read_frames"][:frame_index], *extra, *receipt["read_frames"][frame_index:]]
        expected = [*observations[:index], *rows, *observations[index:]]
        self.assertEqual([n for n, _, _ in expected[index - 2:index + 2]], [720, 677, 770, 646])
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        self.assertEqual((len(frames), len(line.encode("ascii"))), (184, 4057) if pending else (183, 4035))
        self.assertTrue(json.loads(line)[4].startswith(f"v12:{len(frames):03d}:"))
        self.assertLessEqual(len(line.encode("ascii")), 4096)
        self.assertEqual(read(io.StringIO(line)), proof)
        boundary = {**proof, "rust_bootstraps": proof["rust_bootstraps"] * 10 ** (4096 - len(line))}
        exact = encode(boundary)
        self.assertEqual(len(exact.encode("ascii")), 4096)
        self.assertEqual(read(io.StringIO(exact)), boundary)
        with self.assertRaises(RuntimeError):
            read(io.StringIO(exact.rstrip("\n") + "x\n"))
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.download_actions):
            self.assertEqual(verify(expected, frames, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            for bad_rows, bad_frames in (
                (observations, frames),
                (expected, receipt["read_frames"]),
                ([*expected, (778, "tools/call", 144)], frames),
                ([*expected, (779, "tools/call", 144)], frames),
                ([*expected[:index - 1], *rows, expected[index - 1], *expected[index + 1:]], frames),
                (expected, [*frames[:frame_index - 1], *extra, frames[frame_index - 1], *frames[frame_index + 1:]]),
                (expected, [*frames[:frame_index], [144, *extra[0][1:]], *frames[frame_index + 1:]]),
                (expected, [*frames[:frame_index], [*extra[0][:3], "relai_browser:tabs"], *frames[frame_index + 1:]]),
            ):
                with self.assertRaises(RuntimeError):
                    verify(bad_rows, bad_frames, withheld=True, pending_start=pending)
        self.assert_installed_upload_receipt(proof, verify, expected, pending, with_start=True, with_download=True)
        for bad in (b"".join([*lines, lines[0]]), lines[0].replace(b"tools/call", b"resources/read")):
            with self.assertRaisesRegex(RuntimeError, "dispatch frame was invalid"):
                SMOKE["private_read_dispatches"](bad + self.end)

        self.assert_download_batch_wire_boundary(proof, pending)
        self.assert_batch_receipt(proof, verify, expected, pending)

    def assert_batch_receipt(self, receipt, verify, observations, pending):
        index = next(i for i, row in enumerate(observations) if row[0] == 660)
        frame_index = next(i for i, row in enumerate(receipt["read_frames"]) if row[3] == "relai_computer:displays")
        # Distinct actual child set per request, not a promotion based only
        # on the old inner Display receipt or a global count of processes.
        self.assertEqual(SMOKE["COORDINATED_PROBES"][661], "relai_computer:batch")
        self.assertEqual(SMOKE["SUPERVISOR_V12_ROUTES"][7], ("tools/call", "relai_computer:batch"))
        lines = [f"RELAI_DEB_COMPUTER_BATCH_DISPATCH={2147483647-n} tools/call 00000000-0000-4000-8000-{n:012d}\n".encode()
                 for n in (779, 780)]
        extra = SMOKE["private_read_dispatches"](b"".join(lines) + self.end)
        with self.assertRaises(RuntimeError):
            SMOKE["private_read_dispatches"](b"".join([*lines, lines[0]]) + self.end)
        joined = list(observations)
        joined[index + 1] = (661, "tools/call", (extra[0][0], observations[index + 1][2]))
        joined.insert(index + 2, (780, "tools/call", extra[1][0]))
        self.assertEqual([n for n, _, _ in joined[index-1:index+4]], [530, 660, 661, 780, 536])
        frames = list(receipt["read_frames"])
        frames[frame_index+2:frame_index+2] = extra
        proof = {**receipt, "read_frames": frames}
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        line = encode(proof)
        self.assertEqual(len(frames), 186 if pending else 185)
        self.assertLessEqual(len(line.encode("ascii")), 4096)
        self.assertEqual(read(io.StringIO(line)), proof)
        exact = {**proof, "rust_bootstraps": proof["rust_bootstraps"] * 10 ** (4096 - len(line))}
        boundary = encode(exact)
        self.assertEqual(len(boundary.encode("ascii")), 4096)
        self.assertEqual(read(io.StringIO(boundary)), exact)
        with self.assertRaises(RuntimeError):
            read(io.StringIO(boundary.rstrip("\n") + "x\n"))
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.batch_actions,
                             COORDINATED_PROBES=SMOKE["COORDINATED_PROBES"]):
            self.assertEqual(verify(joined, frames, withheld=True, pending_start=pending), [13, 27, 14, 15, 16, 23, 32])
            with self.assertRaises(RuntimeError):
                verify(observations, receipt["read_frames"], withheld=True, pending_start=pending)
            for column, bad in enumerate((frames[frame_index+1][0], "resources/read",
                                          frames[frame_index+1][2], "relai_computer:displays")):
                wrong = copy.deepcopy(frames)
                wrong[frame_index+2][column] = bad
                with self.assertRaises(RuntimeError):
                    verify(joined, wrong, withheld=True, pending_start=pending)
            for j in (frame_index+1, frame_index+2):
                wrong = frames.copy()
                wrong[j], wrong[j+1] = wrong[j+1], wrong[j]
                with self.assertRaises(RuntimeError):
                    verify(joined, wrong, withheld=True, pending_start=pending)

        self.assert_batch_upload_receipt(proof, verify, joined, pending)

    def assert_batch_upload_receipt(self, batch_proof, verify, observations, pending_start):
        # Reuse the exact Start/Download/Batch fixture, including the two
        # ordered owners of #661 and #780's separate refused-effect proof.
        encode, read, codec = (SMOKE[key] for key in (
            "encode_supervisor_receipt", "read_supervisor_receipt", "supervisor_binding_codec"))
        grouped = SMOKE["COORDINATED_PROBES"]
        calls, cursor = [], 0
        for observation in observations:
            count = 1 + (observation[0] in grouped)
            calls.append((observation, batch_proof["read_frames"][cursor:cursor + count]))
            cursor += count
        self.assertEqual(cursor, len(batch_proof["read_frames"]))
        index = next(i for i, (row, _) in enumerate(calls) if row[0] == 770) + 1
        pid = 2147483647 - 760
        marker = f"RELAI_DEB_BROWSER_UPLOAD_DISPATCH={pid} tools/call 00000000-0000-4000-8000-000000000760\n".encode()
        trace = SMOKE["private_read_dispatches"](marker + self.end)
        calls.insert(index, ((760, "tools/call", pid), trace))
        self.assertEqual([row[0] for row, _ in calls[index-2:index+2]], [677, 770, 760, 646])

        # Keep the original 4096-byte bound and use the real scheduler and
        # canonical decoder for both independent pending conditions.
        sizes = {
            (False, False, False): (183, "v12", 4034, 4034),
            (False, False, True): (183, "v12", 4037, 4037),
            (False, True, False): (184, "v12", 4055, 4055),
            (False, True, True): (184, "v12", 4058, 4058),
            (True, False, False): (186, "v13", 3959, 4100),
            (True, False, True): (186, "v13", 3962, 4102),
            (True, True, False): (187, "v13", 3981, 4122),
            (True, True, True): (187, "v13", 3984, 4123),
        }
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.batch_upload_actions,
                             COORDINATED_PROBES=grouped):
            for (withheld, start, pending_exec), (count, version, size, old_size) in sizes.items():
                if start != pending_start:
                    continue
                schedule = [call for call in calls if withheld or call[0][0] not in (17, 23, 140)]
                if pending_exec:
                    early = schedule.pop(next(i for i, (row, _) in enumerate(schedule) if row[0] == 101))
                    schedule.insert(next(i for i, (row, _) in enumerate(schedule) if row[0] == 27), early)
                observed = [row for row, _ in schedule]
                wire = [frame for _, rows in schedule for frame in rows]
                proof = {**batch_proof, "read_frames": wire}
                line = encode(proof)
                envelope = json.loads(line)
                self.assertEqual((len(wire), len(line)), (count, size))
                self.assertTrue(envelope[4].startswith(f"{version}:{count:03d}:"))
                self.assertEqual(read(io.BytesIO(line.encode("ascii"))), proof)
                self.assertEqual(verify(observed, wire, withheld=withheld,
                                        pending_start=pending_start, pending_exec=pending_exec),
                                 [13, 27, 14, 15, 16] + ([23] if withheld else []) + [32])
                envelope[4] = codec(proof, decoding=False, v12_wire=True)["read_frames"]
                old = json.dumps(envelope, separators=(",", ":")) + "\n"
                self.assertEqual(len(old), old_size)
                if withheld:
                    with self.assertRaisesRegex(RuntimeError, "at EOF"):
                        read(io.BytesIO(old.encode("ascii")))
                else:
                    self.assertEqual(old, line)
        self.assert_browser_screenshot_receipt(
            {**batch_proof, "read_frames": [frame for _, rows in calls for frame in rows]},
            verify, [row for row, _ in calls], pending_start)

    def assert_download_batch_wire_boundary(self, download_proof, pending):
        # This reproduces the measured next integration limit without making
        # Batch an installed owner in this patch. Give the projection the
        # same seven-bit route cost using the currently unused Upload slot.
        encode, read, codec = (SMOKE[key] for key in (
            "encode_supervisor_receipt", "read_supervisor_receipt", "supervisor_binding_codec"))
        batch = ("tools/call", "relai_computer:batch")
        slots = SMOKE["SUPERVISOR_V12_ROUTES"]
        if batch not in slots:
            slots = tuple(batch if pair == ("tools/call", "relai_browser:upload") else pair for pair in slots)
        frames = list(download_proof["read_frames"])
        after_displays = max(i for i, row in enumerate(frames) if row[3] == "relai_computer:displays") + 1
        frames[after_displays:after_displays] = [
            [2147483647 - n, "tools/call", f"00000000-0000-4000-8000-{n:012d}", batch[1]]
            for n in (779, 780)
        ]
        proof = {**download_proof, "read_frames": frames}
        self.assertEqual(len(frames), 186 if pending else 185)
        with mock.patch.dict(codec.__globals__, SUPERVISOR_V12_ROUTES=slots):
            old = json.loads(encode(download_proof))
            old[4] = codec(proof, decoding=False, v12_wire=True)["read_frames"]
            old_line = json.dumps(old, separators=(",", ":")) + "\n"
            self.assertEqual(len(old_line), 4100 if pending else 4079)
            line = encode(proof)
            self.assertEqual(read(io.BytesIO(line.encode("ascii"))), proof)
            if pending:
                self.assertTrue(json.loads(line)[4].startswith("v13:186:"))
                self.assertEqual(len(line), 3960)
                with self.assertRaisesRegex(RuntimeError, "at EOF"):
                    read(io.BytesIO(old_line.encode("ascii")))
            else:
                self.assertEqual(line, old_line)

    def assert_next_dense_receipt(self, proof, pending_start):
        # Virtual wire budget only: use actual Start test rows and the planned
        # fixture order, without installing or adding any of those owners here.
        # The still-unassigned Batch ordinal is represented by an existing
        # reserved route: a V12 ordinal costs exactly seven bits either way.
        encode, read, codec = (SMOKE[key] for key in (
            "encode_supervisor_receipt", "read_supervisor_receipt", "supervisor_binding_codec"))
        def probe(row):
            return int(row[2].rsplit("-", 1)[1])

        def fixture(withheld, pending_exec):
            frames = [row for row in proof["read_frames"] if withheld or probe(row) not in (17, 23, 140)]
            for anchor, additions in (
                (640, [(690, "screenshot"), (691, "screenshot")]),
                (680, [(671, "interact")]), (677, [(770, "download")]),
                (661, [(779, "upload"), (780, "upload")]),
            ):
                index = next(i for i, row in enumerate(frames) if probe(row) == anchor) + 1
                frames[index:index] = [
                    [2147483647 - n, "tools/call", f"00000000-0000-4000-8000-{n:012d}", "relai_browser:" + action]
                    for n, action in additions
                ]
            if pending_exec:
                result = frames.pop(next(i for i, row in enumerate(frames) if probe(row) == 101))
                frames.insert(next(i for i, row in enumerate(frames) if probe(row) == 27), result)
            return {**proof, "read_frames": frames}

        for withheld in (False, True):
            for pending_exec in (False, True):
                with self.subTest(withheld=withheld, pending_start=pending_start, pending_exec=pending_exec):
                    candidate = fixture(withheld, pending_exec)
                    frames = candidate["read_frames"]
                    count = (188 if withheld else 185) + int(pending_start)
                    self.assertEqual(len(frames), count)
                    line = encode(candidate)
                    v13 = withheld or pending_start
                    self.assertTrue(json.loads(line)[4].startswith(f"v{13 if v13 else 12}:{count:03d}:"))
                    self.assertEqual(read(io.StringIO(line)), candidate)
                    self.assertIn("resources/read", {row[1] for row in frames})
                    if count <= SMOKE["SUPERVISOR_V12_MAX_ROWS"]:
                        token = codec(candidate, decoding=False, v12_wire=True)["read_frames"]
                        old = json.loads(encode(proof))
                        old[4] = token
                        old_line = json.dumps(old, separators=(",", ":")) + "\n"
                        self.assertEqual(len(old_line) > 4096, v13)
                        if v13:
                            with self.assertRaisesRegex(RuntimeError, "at EOF"):
                                read(io.StringIO(old_line))
                    if v13:
                        self.assertLessEqual(len(line), 4030)
                        exact = {**candidate, "rust_bootstraps": proof["rust_bootstraps"] * 10 ** (4096 - len(line))}
                        seam = encode(exact)
                        self.assertEqual(len(seam), 4096)
                        raw = seam.encode("ascii")
                        self.assertEqual(read(io.BytesIO(raw)), exact)
                        with mock.patch.dict(read.__globals__, supervisor_base93_decode=mock.Mock(
                                side_effect=AssertionError("decoded an oversized or incomplete line"))):
                            for bad in (raw[:-1], raw + b"x", raw + line.encode("ascii"),
                                        raw[:-1] + b"\r\n", raw[:-2] + b"\r\n"):
                                with self.assertRaisesRegex(RuntimeError, "at EOF"):
                                    read(io.BytesIO(bad))
                        with self.assertRaisesRegex(RuntimeError, "proof bound"):
                            encode({**exact, "rust_bootstraps": exact["rust_bootstraps"] * 10})

        if pending_start:
            # Three more exact synthetic rows in the same wide-PID mixed
            # schedule characterize capacity, not additional action coverage.
            candidate = fixture(True, True)
            frames = candidate["read_frames"] + [
                [2147483647 - n, "tools/call", f"00000000-0000-4000-8000-{n:012d}", "relai_browser:download"]
                for n in (901, 902, 903)
            ]
            extended = {**candidate, "read_frames": frames}
            line = encode(extended)
            self.assertEqual(len(frames), SMOKE["SUPERVISOR_V13_MAX_ROWS"])
            self.assertLessEqual(len(line), 4096)
            self.assertEqual(read(io.StringIO(line)), extended)
            with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                encode({**extended, "read_frames": frames + [
                    [13, "tools/call", "00000000-0000-4000-8000-000000000904", "relai_browser:download"]
                ]})

    def assert_projected_v10_receipt(self, receipt, verify, observations, pending):
        # Reserve no public probe numbers: this isolates the projected full
        # frame cost from the two owners' independently integrated schedules.
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        frames = receipt["read_frames"]
        added = [[2147481120 + index, "tools/call", f"01234567-89ab-4def-a123-abcdef{index:06x}", binding]
                 for index, binding in enumerate(("relai_publish:push", "relai_computer:displays", "relai_computer:displays"))]
        proof = {**receipt, "read_frames": frames + added}
        self.assertEqual(len(proof["read_frames"]), 168 if pending else 167)
        line = encode(proof)
        self.assertEqual(len(line.encode("ascii")), 4089 if pending else 4065)
        decoded = read(io.StringIO(line))
        self.assertEqual(decoded, proof)
        token = json.loads(line)[4]
        self.assertTrue(token.startswith(f"v10:{len(proof['read_frames']):03d}:"))
        route_table = (*SMOKE["SUPERVISOR_ROUTES"], ("tools/call", "relai_browser:tabs"),
                       ("tools/call", "relai_publish:push"), ("tools/call", "relai_computer:displays"))
        expected = "11111110000000"
        for pid, method, key, binding in proof["read_frames"]:
            uuid_bits = f"{uuid.UUID(key).int:0128b}"
            expected += (f"{pid & ((1 << 24) - 1):024b}" + uuid_bits[:48] + uuid_bits[52:64]
                         + uuid_bits[66:] + f"{route_table.index((method, binding)):07b}")
        expected += "0" * (-len(expected) % 8)
        self.assertEqual("".join(f"{byte:08b}" for byte in base64.b85decode(token[8:])), expected)
        # The exact existing observations still join to their independently
        # pinned PIDs and route identities after decode, never to row counts.
        existing = decoded["read_frames"][:-3]
        with mock.patch.dict(verify.__globals__, ADDITIONAL_ACTION_PROBES=self.complete_actions):
            self.assertEqual(verify(observations, existing, withheld=True, pending_start=pending),
                             [13, 27, 14, 15, 16, 23, 32])
            bad = [[2301, *existing[0][1:]], *existing[1:]]
            with self.assertRaisesRegex(RuntimeError, "expected pinned owner set"):
                verify(observations, bad, withheld=True, pending_start=pending)
        low = {**proof, "read_frames": [[pid & ((1 << 22) - 1), *frame]
                                        for pid, *frame in proof["read_frames"]]}
        self.assertEqual(len(encode(low)), len(line))
        self.assertEqual(read(io.StringIO(encode(low))), low)
        exact = {**proof, "rust_bootstraps": proof["rust_bootstraps"] * 10 ** (4096 - len(line))}
        exact_line = encode(exact)
        self.assertEqual(len(exact_line), 4096)
        self.assertEqual(read(io.StringIO(exact_line)), exact)
        with self.assertRaisesRegex(RuntimeError, "proof bound"):
            encode({**exact, "rust_bootstraps": 10 * exact["rust_bootstraps"]})
        with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded a forbidden line")):
            for broken in (exact_line + " ", exact_line[:-1], exact_line + line):
                with self.assertRaisesRegex(RuntimeError, "at EOF"):
                    read(io.StringIO(broken))
            with self.assertRaisesRegex(RuntimeError, "Malformed supervisor frame sequence"):
                SMOKE["supervisor_binding_codec"]({"read_frames": "v10:169:" + token[8:]}, decoding=True)
        if pending:
            extra = [2147481150, "tools/call", "01234567-89ab-4def-a123-abcdef000010", "relai_computer:displays"]
            with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                encode({**proof, "read_frames": [*proof["read_frames"], extra]})
            # Process Start's pending Result is an ordinary row, even though
            # the coordinator has a separate prefix. It cannot drift blocks.
            pending_pid = next(pid for number, _, pid in observations if number == 104)
            moved = [[(126 << 24) | 104, *frame] if pid == pending_pid else [pid, *frame]
                     for pid, *frame in proof["read_frames"]]
            with self.assertRaisesRegex(RuntimeError, "proof bound"):
                encode({**proof, "read_frames": moved})

    def assert_projected_v11_receipt(self, receipt, pending):
        # Exercise the full eight-row capacity without injecting new probes
        # into any installed schedule. Every selected action must separately
        # prove its own private marker, physical child, method and ordering.
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        bindings = ("relai_browser:navigate", "relai_browser:close_tab", "relai_browser:stop",
                    "relai_browser:start", "relai_browser:handoff", "relai_ui:network")
        routes = (*SMOKE["SUPERVISOR_ROUTES"], ("tools/call", "relai_browser:tabs"),
                  ("tools/call", "relai_publish:push"), ("tools/call", "relai_computer:displays"),
                  *(("tools/call", name) for name in bindings))
        self.assertEqual(len(routes), 73)
        extra = [[2147483647 - 64000 + i, "tools/call", f"01234567-89ab-4def-{'89ab'[i % 4]}123-abcdef{i:06x}", name]
                 for i, name in enumerate((*bindings, "relai_browser:start", "relai_ui:network"))]
        frames = receipt["read_frames"] + extra
        proof = {**receipt, "read_frames": frames}
        line = encode(proof)
        count = 176 if pending else 175
        self.assertEqual(len(frames), count)
        self.assertEqual(read(io.StringIO(line)), proof)
        token = json.loads(line)[4]
        self.assertTrue(token.startswith(f"v11:{count:03d}:"))
        # Independent oracle: two full 31-bit origins followed by ordered
        # deltas, the exact UUIDv4 variable bits and seven-bit route codes.
        ordinary = [row[0] for row in frames if row[3] != "relai_compose:default"]
        self.assertEqual((max(ordinary) - min(ordinary)).bit_length(), 16)
        expected = f"{16:05b}{min(ordinary):031b}{30014:031b}"
        for pid, method, correlation, key in frames:
            base = 30014 if key == "relai_compose:default" else min(ordinary)
            bits = f"{uuid.UUID(correlation).int:0128b}"
            expected += (f"{pid - base:016b}" + bits[:48] + bits[52:64]
                         + bits[66:] + f"{routes.index((method, key)):07b}")
        expected += "0" * (-len(expected) % 8)
        self.assertEqual("".join(f"{byte:08b}" for byte in base64.b85decode(token[8:])), expected)
        self.assertEqual(len(line), 4069 if pending else 4047)
        exact = {**proof, "rust_bootstraps": proof["rust_bootstraps"] * 10 ** (4096 - len(line))}
        boundary = encode(exact)
        self.assertEqual(len(boundary), 4096)
        self.assertEqual(read(io.StringIO(boundary)), exact)
        with self.assertRaisesRegex(RuntimeError, "proof bound"):
            encode({**exact, "rust_bootstraps": exact["rust_bootstraps"] * 10})
        with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded a forbidden line")):
            for bad in (boundary[:-1], boundary + "x", boundary + line):
                with self.assertRaisesRegex(RuntimeError, "at EOF"):
                    read(io.StringIO(bad))
            with self.assertRaisesRegex(RuntimeError, "Malformed supervisor frame sequence"):
                SMOKE["supervisor_binding_codec"]({"read_frames": "v11:177:" + token[8:]}, decoding=True)
        if pending:
            with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                encode({**proof, "read_frames": frames + [extra[0]]})
            with self.assertRaisesRegex(RuntimeError, "proof bound"):
                encode({**proof, "read_frames": [*frames[:-1], [1, *frames[-1][1:]]]})

    def test_v12_exact_browser_pairs_and_successive_physical_pid_deltas(self):
        # Size the envelope, not a substitute for the actual child/probe join.
        # Include negative jumps, a long burst, a stride over 31, both ends of
        # the 31-bit PID space and every independently admitted method ordinal.
        names = ("snapshot", "screenshot", "resume", "open_tab", "interact", "upload", "download")
        routes = (*SMOKE["SUPERVISOR_ROUTES"], ("tools/call", "relai_browser:tabs"),
                  *SMOKE["SUPERVISOR_V10_ROUTES"], *SMOKE["SUPERVISOR_V11_ROUTES"],
                  *(("tools/call", "relai_browser:" + name) for name in names),
                  ("tools/call", "relai_computer:batch"))
        self.assertEqual(len(set(routes)), 81)
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]

        def rows(pids):
            items = []
            for i, pid in enumerate(pids):
                method, key = routes[(73 + i) % len(routes)]
                correlation = str(uuid.UUID(int=(1 << 127) + i * 0x123456789abcdeff123456, version=4))
                items.append([pid, method, correlation, key])
            return items

        def oracle(sequence):
            diffs = [r[0] - l[0] for l, r in zip(sequence, sequence[1:])]
            bias = sorted(diffs)[(len(diffs) - 1) // 2] if diffs else 0
            bits = f"{bias % (1 << 32):032b}{sequence[0][0]:031b}"
            for step in diffs:
                offset = step - bias
                unsigned = (offset << 1) ^ (offset >> 32)
                while unsigned >= 64:
                    bits += "1" + f"{unsigned & 63:06b}"
                    unsigned >>= 6
                bits += "0" + f"{unsigned:06b}"
            for _, method, correlation, key in sequence:
                u = f"{uuid.UUID(correlation).int:0128b}"
                bits += u[:48] + u[52:64] + u[66:] + f"{routes.index((method, key)):07b}"
            bits += "0" * (-len(bits) % 8)
            return bits

        pids = [21009]
        jumps = (9, 14, 18, 1024, 37, 24, 11, 5, 8, 160)
        for i in range(1, 185):
            pids.append(pids[-1] + jumps[i % len(jumps)])
        cases = (
            [2147483647], [2147483647, 1], [2, 2147483647, 1, 2147483646, 3],
            [2147483647 - i * 200 for i in range(188)], pids[:182], pids,
        )
        for values in cases:
            frames = rows(values)
            proof = {**self.envelope(frames), "code": -255, "exited_at": 1.7976931348623157e+308,
                     "reaped": 2**64 - 1, "drain_ms": 2**64 - 1, "rust_bootstraps": 9999}
            line = encode(proof)
            self.assertEqual(read(io.StringIO(line)), proof)
            token = json.loads(line)[4]
            self.assertTrue(token.startswith(f"v12:{len(frames):03d}:"))
            self.assertEqual("".join(f"{byte:08b}" for byte in base64.b85decode(token[8:])), oracle(frames))
            if len(frames) >= 182:
                self.assertEqual(len(line), {182: 3987, 185: 4052, 188: 4074}[len(frames)])
            if len(frames) == 188:
                over = frames + [[9494, "tools/call", "00000000-0000-4000-8000-000000000189", "relai_browser:upload"]]
                with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                    SMOKE["supervisor_binding_codec"]({**proof, "read_frames": over}, decoding=False, v12_wire=True)
                exact = {**proof, "rust_bootstraps": proof["rust_bootstraps"] * 10 ** (4096 - len(line))}
                boundary = encode(exact)
                self.assertEqual(len(boundary), 4096)
                self.assertEqual(read(io.StringIO(boundary)), exact)
                old = json.loads(boundary)
                old[0] *= 10
                oversized_v12 = json.dumps(old, separators=(",", ":")) + "\n"
                self.assertEqual(len(oversized_v12), 4097)
                with self.assertRaisesRegex(RuntimeError, "at EOF"):
                    read(io.StringIO(oversized_v12))
                dense = {**exact, "rust_bootstraps": old[0]}
                compact = encode(dense)
                self.assertTrue(json.loads(compact)[4].startswith("v13:188:"))
                self.assertEqual(read(io.StringIO(compact)), dense)
                for corrupted in (boundary[:-1], boundary + "x", boundary + line):
                    with self.assertRaisesRegex(RuntimeError, "at EOF"):
                        read(io.StringIO(corrupted))
        spread = [n if n % 2 else 2147483647 - n for n in range(1, 189)]
        with self.assertRaisesRegex(RuntimeError, "proof bound"):
            encode(self.envelope(rows(spread)))

    def test_v13_rejects_aliases_and_preserves_full_unsigned_values(self):
        digits = SMOKE["SUPERVISOR_BASE93"]
        alpha_encode, alpha_decode = SMOKE["supervisor_base93_encode"], SMOKE["supervisor_base93_decode"]
        codec, encode, read = (SMOKE[key] for key in (
            "supervisor_binding_codec", "encode_supervisor_receipt", "read_supervisor_receipt"))
        self.assertEqual(len(set(digits)), 93)
        for raw in (b"", b"\0", b"\0\0\xff", bytes(range(256))):
            value = alpha_encode(raw)
            self.assertEqual(alpha_decode(value), raw)
            for invalid in ("", " " + value, '\"' + value, "\\" + value, "#", "\x7f" + value):
                with self.assertRaises(RuntimeError):
                    alpha_decode(invalid)

        count = SMOKE["SUPERVISOR_V13_MIN_ROWS"]
        pids = [2147483647 - 3 * i for i in range(count)]
        frames = [
            [pid, "resources/read" if i == 6 else "tools/call",
             str(uuid.UUID(int=((1 << 128) - (i + 1) * 0x123456789abcdeff123456), version=4)),
             "relai_read:default" if i == 6 else "relai_browser:snapshot"]
            for i, pid in enumerate(pids)
        ]
        proof = self.envelope(frames)
        token = codec(proof, decoding=False, v13_wire=True)["read_frames"]
        raw = alpha_decode(token[8:])
        self.assertEqual(raw[0] >> 7, 1)  # all centered residuals are zero
        self.assertEqual(codec({"read_frames": token}, decoding=True), {"read_frames": frames})
        self.assertTrue(json.loads(encode(proof))[4].startswith("v12:"))
        alternate = json.loads(encode(proof))
        alternate[4] = token
        with self.assertRaisesRegex(RuntimeError, "not a canonical envelope"):
            read(io.StringIO(json.dumps(alternate, separators=(",", ":")) + "\n"))

        pad = -(64 + count - 1 + count * 129) % 8
        self.assertGreater(pad, 0)
        wrong_bits = (int.from_bytes(raw, "big") & ~((127 << pad))) | (127 << pad)
        for bad in ("v13:000:" + token[8:], token[:8] + " " + token[8:],
                    token[:8] + alpha_encode(bytes([raw[0] ^ 128]) + raw[1:]),
                    token[:8] + alpha_encode(raw[:-1] + bytes([raw[-1] | 1])),
                    token[:8] + alpha_encode(wrong_bits.to_bytes(len(raw), "big"))):
            with self.assertRaises(RuntimeError):
                codec({"read_frames": bad}, decoding=True)

        # Dense mode may instead preserve the regular varints when most
        # offsets are nonzero. This also leaves room for non-monotone PIDs.
        p = 50000
        other = []
        for i, row in enumerate(frames):
            p += 1 + i % 9 if i % 2 else 13 + (i % 7) * 17
            other.append([p, *row[1:]])
        other[7][0], other[8][0] = other[8][0], other[7][0]
        token = codec(self.envelope(other), decoding=False, v13_wire=True)["read_frames"]
        self.assertEqual(alpha_decode(token[8:])[0] >> 7, 0)
        self.assertEqual(codec({"read_frames": token}, decoding=True), {"read_frames": other})
        for row in ([other[0][0], *other[-1][1:]], [*other[-1][:2], *other[0][2:]]):
            with self.assertRaisesRegex(RuntimeError, "Duplicate"):
                codec(self.envelope([*other[:-1], row]), decoding=False, v13_wire=True)

        pid_decode = SMOKE["read_supervisor_pid_deltas"]
        for flag, residual, error in (("0", "0000000", "PID zero mode"),
                                      ("1", "10000000", "PID zero")):
            bits = flag + f"{3:032b}{1:031b}" + residual + "0" * 258
            with self.assertRaisesRegex(RuntimeError, error):
                pid_decode(int(bits, 2), len(bits), 2, 129, v13_wire=True)

    def test_separate_installed_uri_receipt_preserves_original_full_matrix(self):
        route = ("tools/call", "relai_desktop:open_uri")
        self.assertEqual(len(SMOKE["SUPERVISOR_ROUTES"]), 64)
        self.assertEqual(SMOKE["SUPERVISOR_V12_ROUTES"][7:9],
                         (("tools/call", "relai_computer:batch"), route))
        self.assertEqual(SMOKE["SUPERVISOR_V13_MAX_ROWS"], 192)
        self.assertEqual(SMOKE["SUPERVISOR_RECEIPT_LIMIT"], 4096)
        self.assertTrue({811, 812, 813, 814}.isdisjoint(SMOKE["ADDITIONAL_ACTION_PROBES"]))
        lines = [f"RELAI_DEB_DESKTOP_OPEN_URI_DISPATCH={pid} tools/call 00000000-0000-4000-8000-{n:012d}\n".encode()
                 for n, pid in ((811, 2147483647), (812, 1), (813, 9), (814, 11))]
        frames = SMOKE["private_read_dispatches"](b"".join(lines) + self.end)
        proof = self.envelope(frames)
        wire = SMOKE["encode_supervisor_receipt"](proof)
        self.assertTrue(json.loads(wire)[4].startswith("v12:004:"))
        self.assertLess(len(wire.encode("ascii")), 4096)
        self.assertEqual(SMOKE["read_supervisor_receipt"](io.StringIO(wire)), proof)
        verify = SMOKE["verify_desktop_open_uri_dispatches"]
        observations = [(811, "tools/call", 2147483647), (812, "tools/call", 1),
                        (813, "tools/call", 9), (814, "tools/call", 11)]
        verify(observations, frames)
        for altered in (None, [], frames[:-1], frames[::-1], frames + frames[:1],
                        [*frames[:-1], [11, "tools/call", frames[0][2], route[1]]],
                        [*frames[:-1], [11, "tools/call", frames[-1][2], "relai_read:default"]]):
            with self.assertRaises(RuntimeError):
                verify(observations, altered)

    def test_separate_reveal_lifetime_preserves_existing_route_ordinals_and_exact_child_join(self):
        route = ("tools/call", "relai_desktop:reveal_path")
        self.assertEqual(len(SMOKE["SUPERVISOR_ROUTES"]), 64)
        self.assertEqual(SMOKE["SUPERVISOR_V12_ROUTES"][8:10],
                         (("tools/call", "relai_desktop:open_uri"), route))
        self.assertNotIn(route, SMOKE["SUPERVISOR_ROUTES"])
        self.assertTrue({804, 805}.isdisjoint(SMOKE["ADDITIONAL_ACTION_PROBES"]))
        prefix = b"RELAI_DEB_DESKTOP_REVEAL_DISPATCH="
        lines = [prefix + f"{pid} tools/call {key}\n".encode("ascii") for pid, key in (
            (2147483647, "00000000-0000-4000-8000-000000000804"),
            (1, "00000000-0000-4000-8000-000000000805"))]
        decoder = SMOKE["private_read_dispatches"]
        frames = decoder(b"".join(lines) + self.end)
        proof = self.envelope(frames)
        wire = SMOKE["encode_supervisor_receipt"](proof)
        self.assertTrue(json.loads(wire)[4].startswith("v12:002:"))
        self.assertLess(len(wire.encode("ascii")), 4096)
        self.assertEqual(SMOKE["read_supervisor_receipt"](io.StringIO(wire)), proof)
        verify = SMOKE["verify_desktop_reveal_dispatches"]
        observations = [(804, "tools/call", 2147483647), (805, "tools/call", 1)]
        verify(observations, frames)
        for altered in (None, [], frames[:-1], frames[::-1], frames + frames[:1],
                        [frames[0], [1, "tools/call", frames[0][2], route[1]]],
                        [frames[0], [1, "tools/call", frames[1][2], "relai_read:default"]]):
            with self.assertRaises(RuntimeError):
                verify(observations, altered)
        for bad in (b"".join(lines + lines[:1]) + self.end, self.end + b"".join(lines),
                    b"".join(lines).replace(b"tools/call", b"resources/read", 1) + self.end):
            with self.assertRaises(RuntimeError):
                decoder(bad)

    def test_open_path_appends_its_own_receipt_without_reusing_reveal_ordinals(self):
        route = ("tools/call", "relai_desktop:open_path")
        self.assertEqual(SMOKE["SUPERVISOR_V12_ROUTES"][10:11], (route,))
        self.assertNotIn(route, SMOKE["SUPERVISOR_ROUTES"])
        self.assertTrue({821, 822}.isdisjoint(SMOKE["ADDITIONAL_ACTION_PROBES"]))
        lines = b"".join(
            f"RELAI_DEB_DESKTOP_OPEN_PATH_DISPATCH={pid} tools/call 00000000-0000-4000-8000-{n:012d}\n".encode()
            for n, pid in ((821, 2147483647), (822, 1)))
        frames = SMOKE["private_read_dispatches"](lines + self.end)
        proof = self.envelope(frames)
        wire = SMOKE["encode_supervisor_receipt"](proof)
        self.assertEqual(SMOKE["read_supervisor_receipt"](io.StringIO(wire)), proof)
        verify = SMOKE["verify_desktop_open_path_dispatches"]
        observations = [(821, "tools/call", 2147483647), (822, "tools/call", 1)]
        verify(observations, frames)
        for altered in (frames[::-1], frames[:-1], [frames[0], [1, "tools/call", frames[1][2], "relai_desktop:reveal_path"]]):
            with self.assertRaises(RuntimeError):
                verify(observations, altered)

    def test_gtk_application_receipt_is_distinct_from_each_existing_desktop_association(self):
        route = ("tools/call", "relai_desktop:launch_application")
        self.assertEqual(SMOKE["SUPERVISOR_V12_ROUTES"][11:], (route,))
        self.assertNotIn(route, SMOKE["SUPERVISOR_ROUTES"])
        self.assertTrue(set(range(831, 839)).isdisjoint(SMOKE["ADDITIONAL_ACTION_PROBES"]))
        lines = b"".join(
            f"RELAI_DEB_DESKTOP_APPLICATION_DISPATCH={pid} tools/call 00000000-0000-4000-8000-{n:012d}\n".encode()
            for n, pid in ((831, 2147483647), (832, 1)))
        frames = SMOKE["private_read_dispatches"](lines + self.end)
        proof = self.envelope(frames)
        wire = SMOKE["encode_supervisor_receipt"](proof)
        self.assertEqual(SMOKE["read_supervisor_receipt"](io.StringIO(wire)), proof)
        verify = SMOKE["verify_desktop_application_dispatches"]
        observations = [(831, "tools/call", 2147483647), (832, "tools/call", 1)]
        verify(observations, frames)
        for altered in (frames[::-1], frames[:-1], [frames[0], [1, "tools/call", frames[0][2], route[1]]],
                        [frames[0], [1, "tools/call", frames[1][2], "relai_desktop:open_path"]]):
            with self.assertRaises(RuntimeError):
                verify(observations, altered)

    def test_v12_rejects_ambiguous_pid_and_route_encodings(self):
        codec = SMOKE["supervisor_binding_codec"]

        def wire(pid=1, stride=0, residual="", ordinal=73, count=1):
            bits = (f"{stride % (1 << 32):032b}{pid:031b}" + residual
                    + "".join(f"{i:0122b}{ordinal:07b}" for i in range(count)))
            raw = int(bits + "0" * (-len(bits) % 8), 2).to_bytes((len(bits) + 7) // 8, "big")
            return f"v12:{count:03d}:" + base64.b85encode(raw).decode("ascii")

        valid = wire(stride=3, residual="0000000", count=2)
        decoded = codec({"read_frames": valid}, decoding=True)["read_frames"]
        self.assertEqual([row[0] for row in decoded], [1, 4])
        self.assertEqual([row[3] for row in decoded], ["relai_browser:snapshot"] * 2)
        for bad in (wire(pid=0), wire(stride=1), wire(ordinal=85), wire(ordinal=72),
                    wire(pid=2147483647, stride=1, residual="0000000", count=2),
                    wire(stride=1, residual="0000010", count=2),
                    wire(stride=0, residual="0000000", count=2),
                    wire(stride=1, count=2),
                    wire(stride=1, residual="1000000" + "0000000", count=2),
                    wire(stride=1, residual="1000000" * 6, count=2), valid[:-1],
                    valid.replace("v12:002:", "v12:189:"), valid + "00000"):
            with self.assertRaises(RuntimeError):
                codec({"read_frames": bad}, decoding=True)
        padded = wire(stride=3, residual="0000000" + "1000010" + "0000001", count=3)
        self.assertEqual([row[0] for row in codec({"read_frames": padded}, decoding=True)["read_frames"]], [1, 4, 40])
        raw = bytearray(base64.b85decode(padded[8:]))
        raw[-1] |= 1
        with self.assertRaisesRegex(RuntimeError, "Noncanonical supervisor frame padding"):
            codec({"read_frames": padded[:8] + base64.b85encode(raw).decode("ascii")}, decoding=True)
        with self.assertRaisesRegex(RuntimeError, "wire mode was ambiguous"):
            codec({"read_frames": decoded}, decoding=False, v11_wire=True, v12_wire=True)

    def test_v11_validates_each_pid_cohort_and_exact_method_binding(self):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        codec = SMOKE["supervisor_binding_codec"]

        def row(pid, index, key="relai_browser:navigate"):
            return [pid, "tools/call", f"01234567-89ab-4def-b123-0000000000{index:02x}", key]

        for width in range(32):
            frames = [row(1, 1)]
            if width:
                frames.append(row(1 + (1 << (width - 1)), 2))
            frames.append(row(2147483647, 3, "relai_compose:default"))
            proof = self.envelope(frames)
            line = encode(proof)
            self.assertEqual(read(io.StringIO(line)), proof)
            self.assertEqual(base64.b85decode(json.loads(line)[4][8:])[0] >> 3, width)
        for bad in (row(1, 2), row(2, 1), row(0, 2), row(2**31, 2), row(True, 2),
                    [2, "resources/read", *row(2, 2)[2:]], row(2, 2, "relai_browser:unknown")):
            with self.assertRaises(RuntimeError):
                encode(self.envelope([row(1, 1), bad]))
        with self.assertRaisesRegex(RuntimeError, "wire mode was ambiguous"):
            codec(self.envelope([row(1, 1)]), decoding=False, v10_wire=True, v11_wire=True)

        def single(width=0, base=1, unused=0, delta=0, route=67):
            uuid_bits = f"{uuid.UUID(row(1, 1)[2]).int:0128b}"
            raw = (f"{width:05b}{base:031b}{unused:031b}" + (f"{delta:0{width}b}" if width else "")
                   + uuid_bits[:48] + uuid_bits[52:64] + uuid_bits[66:] + f"{route:07b}")
            raw += "0" * (-len(raw) % 8)
            return "v11:001:" + base64.b85encode(int(raw, 2).to_bytes(len(raw) // 8, "big")).decode("ascii")

        self.assertEqual(single(), json.loads(encode(self.envelope([row(1, 1)])))[4])
        for token, message in (
            (single(width=1), "Noncanonical supervisor PID layout"),
            (single(unused=1), "Noncanonical supervisor PID layout"),
            (single(width=1, base=0, delta=1), "Noncanonical supervisor PID layout"),
            (single(width=1, base=2147483647, delta=1), "Malformed dispatch PID"),
            (single(base=0), "Malformed dispatch PID"),
            (single(route=66), "without a V11 method/binding pair"),
            (single(route=73), "Unknown installed dispatch route ordinal"),
            (single()[:-1], "Malformed supervisor frame sequence"),
            ("v11:001:", "Malformed supervisor frame sequence"),
        ):
            with self.assertRaisesRegex(RuntimeError, message):
                codec({"read_frames": token}, decoding=True)
        raw = bytearray(base64.b85decode(single()[8:]))
        raw[-1] |= 1
        with self.assertRaisesRegex(RuntimeError, "Noncanonical supervisor frame padding"):
            codec({"read_frames": "v11:001:" + base64.b85encode(raw).decode()}, decoding=True)

    def test_v10_requires_its_exact_pairs_and_a_proven_prefix_for_each_cohort(self):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        codec = SMOKE["supervisor_binding_codec"]

        def row(pid, binding, marker):
            return [pid, "tools/call", f"01234567-89ab-4def-8123-0000000000{marker:02x}", binding]

        high = 1 << 24
        for prefix in range(128):
            with self.subTest(prefix=prefix):
                push = row((prefix + 1) * high - 1, "relai_publish:push", 1)
                compose_prefix = (prefix + 1) % 128
                compose = row((compose_prefix + 1) * high - 1, "relai_compose:default", 2)
                proof = self.envelope([compose, push])
                line = encode(proof)
                self.assertEqual(read(io.StringIO(line)), proof)
                raw = base64.b85decode(json.loads(line)[4][8:])
                self.assertEqual(int.from_bytes(raw[:2], "big") >> 2, (prefix << 7) | compose_prefix)
                for prior in (push, compose):
                    next_pid = (prior[0] + 1) if prior[0] < 2**31 - 1 else 1
                    mismatch = row(next_pid, prior[3], 3)
                    with self.assertRaisesRegex(RuntimeError, "proof bound"):
                        encode(self.envelope([compose, push, mismatch]))
        push = row(15, "relai_publish:push", 1)
        displays = row(16, "relai_computer:displays", 2)
        for bad in ([push[0], *displays[1:]], [*displays[:2], push[2], displays[3]],
                    [displays[0], "resources/read", *displays[2:]], [2**31, *displays[1:]]):
            with self.assertRaises(RuntimeError):
                encode(self.envelope([push, bad]))
        wire = json.loads(encode(self.envelope([push])))
        token = wire[4]
        raw = bytearray(base64.b85decode(token[8:]))

        def replace_raw(value):
            changed = [*wire]
            changed[4] = token[:8] + base64.b85encode(value).decode("ascii")
            return io.StringIO(json.dumps(changed, separators=(",", ":")) + "\n")

        # Toggle an unused Compose prefix. Decoding recovered the same tuple,
        # but the normal envelope check rejects this alternative spelling.
        wrong_prefix = bytearray(raw)
        wrong_prefix[0] ^= 1
        with self.assertRaisesRegex(RuntimeError, "not a canonical envelope"):
            read(replace_raw(wrong_prefix))
        # Replace the independent route ordinal without altering any PID or
        # UUID bits. Ordinal 64 is Tabs, and 67 is not a registered pair.
        for route, diagnostic in ((64, "without a V10 method/binding pair"), (67, "Unknown installed dispatch route ordinal")):
            wrong_route = bytearray(raw)
            wrong_route[-1] = (raw[-1] & 1) | (route << 1)
            with self.assertRaisesRegex(RuntimeError, diagnostic):
                read(replace_raw(wrong_route))
        wrong_padding = bytearray(raw)
        wrong_padding[-1] |= 1
        with self.assertRaisesRegex(RuntimeError, "Noncanonical supervisor frame padding"):
            read(replace_raw(wrong_padding))
        aliases = []
        for code in range(33, 127):
            alternate = token[8:-1] + chr(code)
            try:
                if alternate != token[8:] and base64.b85decode(alternate) == raw:
                    aliases.append(alternate)
            except ValueError:
                pass
        self.assertTrue(aliases)
        with self.assertRaisesRegex(RuntimeError, "Noncanonical supervisor frame sequence"):
            codec({"read_frames": token[:8] + aliases[0]}, decoding=True)
        for header in ("v010:001:", "v10:0001:", "v10:00:", "V10:001:"):
            with self.assertRaisesRegex(RuntimeError, "Malformed supervisor frame sequence"):
                codec({"read_frames": header + token[8:]}, decoding=True)

    def test_tabs_codec_is_closed_and_preserves_full_31_bit_pid_identity(self):
        encode, read = SMOKE["encode_supervisor_receipt"], SMOKE["read_supervisor_receipt"]
        codec = SMOKE["supervisor_binding_codec"]
        for prefix in range(16):
            tab = [(prefix << 27) | ((1 << 27) - 1), "tools/call",
                   f"01234567-89ab-4def-{'89ab'[prefix % 4]}123-000000000640", "relai_browser:tabs"]
            other_pid = ((15 - prefix) << 27) | 1
            compose = [other_pid, "tools/call", "01234567-89ab-4def-8123-000000000014", "relai_compose:default"]
            receipt = self.envelope([compose, tab])
            line = encode(receipt)
            wire = json.loads(line)
            self.assertTrue(wire[4].startswith("v9:002:"))
            self.assertEqual(read(io.StringIO(line)), receipt)
            raw = bytearray(base64.b85decode(wire[4][7:]))
            self.assertEqual(raw[0], (prefix << 4) | (15 - prefix))
            for bad in ([other_pid, *tab[1:]], [*tab[:2], compose[2], tab[3]],
                        [tab[0], "resources/read", *tab[2:]], [0, *tab[1:]], [2**31, *tab[1:]]):
                with self.assertRaises(RuntimeError):
                    encode(self.envelope([compose, bad]))
            # Last row has an ordinal of 64 and ends on a byte boundary.
            # Assign 65 to reject the first non-issued 7-bit code.
            self.assertEqual(raw[-1] & 127, 64)
            raw[-1] |= 1
            with self.assertRaisesRegex(RuntimeError, "Unknown installed dispatch route ordinal"):
                codec({"read_frames": wire[4][:7] + base64.b85encode(raw).decode("ascii")}, decoding=True)
            # Changing only the route to an old ordinal cannot force V9.
            raw[-1] &= 128
            with self.assertRaisesRegex(RuntimeError, "without Browser Tabs"):
                codec({"read_frames": wire[4][:7] + base64.b85encode(raw).decode("ascii")}, decoding=True)
            with self.assertRaisesRegex(RuntimeError, "Unknown installed dispatch method/binding pair"):
                codec(receipt, decoding=False)
        with mock.patch.dict(encode.__globals__, SUPERVISOR_ROUTES=SMOKE["SUPERVISOR_ROUTES"][:-1]):
            with mock.patch.object(base64, "b85decode", side_effect=AssertionError("decoded an invalid route table")):
                with self.assertRaisesRegex(RuntimeError, "receipt was ambiguous"):
                    read(io.StringIO(line))

    def test_text_search_ceiling_requires_the_same_bounded_pinned_child(self):
        observe = SMOKE["observed_search_ceiling"]
        identity = (787, 202)
        pinned = {(900, 202): True}
        limit = b"Max address space         805306368            805306368            bytes\n"

        def check(row, identities=(identity, identity), observed=pinned):
            with mock.patch.dict(observe.__globals__, process_identity=mock.Mock(side_effect=identities)), \
                    mock.patch.object(Path, "open", return_value=io.BytesIO(row)):
                return observe(787, observed)

        self.assertTrue(check(limit))
        self.assertFalse(check(limit, observed={(900, 202): False}))
        self.assertFalse(check(limit, identities=(identity, (787, 203))))
        self.assertFalse(check(limit, identities=((788, 202),)))
        for missing in (b"", limit * 2, limit.replace(b"805306368", b"unlimited"),
                        limit.replace(b"805306368", b"805306369"), limit.replace(b"805306368", b"1024", 1)):
            self.assertFalse(check(missing))

    def test_installed_goal_status_only_promotes_public_observations(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:goal_status"], [110, 111])

    def test_installed_goal_pause_requires_two_mutations_and_bodyless_refusal(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:goal_pause"], [190, 191])
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "goal-pause")
        for name in ("revision", "goalActive", "objective", "chatLink", "state", "goalMutation"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent": {
                    **fail["structuredContent"], name: {}}}}, "goal-pause")

    def test_installed_goal_stop_requires_four_mutations_and_bodyless_refusal(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:goal_stop"], [240, 241, 242, 243])
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "goal-stop")
        for name in ("revision", "goalActive", "objective", "chatLink", "state", "goalMutation"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent": {
                    **fail["structuredContent"], name: {}}}}, "goal-stop")

    def test_installed_goal_resume_requires_two_mutations_and_bodyless_refusal(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:goal_resume"], [280, 281])
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "goal-resume")
        for name in ("revision", "goalActive", "objective", "chatLink", "state", "goalMutation"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent": {
                    **fail["structuredContent"], name: {}}}}, "goal-resume")

    def test_goal_update_owner_loss_reuses_the_unauthenticated_request_after_plan(self):
        # Between the two denials is a successful Work Plan. Its public
        # structuredContent must never overwrite the tools/call envelope.
        body = ast.parse(inspect.getsource(SMOKE["prove_selected_deb_read"]))
        requests = {node.args[0].value: node.args[2].id for node in ast.walk(body)
                    if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == "call"
                    and len(node.args) >= 3 and isinstance(node.args[0], ast.Constant)
                    and node.args[0].value in (308, 309) and isinstance(node.args[2], ast.Name)}
        self.assertEqual(set(requests), {308, 309})
        self.assertEqual(requests[308], requests[309])
        stores = [node for node in ast.walk(body) if isinstance(node, ast.Name)
                  and isinstance(node.ctx, ast.Store) and node.id == requests[309]]
        self.assertEqual(len(stores), 1, "Goal Update request reassigned before the owner-loss probe")

    def test_installed_goal_update_requires_activation_and_two_mutations_and_bodyless_refusal(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:goal_update"], [300, 301, 303])
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "goal-update")
        for name in ("revision", "goalActive", "objective", "chatLink", "state", "goalMutation"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent": {
                    **fail["structuredContent"], name: {}}}}, "goal-update")

    def test_installed_begin_requires_distinct_issuers_and_an_empty_refusal(self):
        self.assertEqual([n for n, v in self.actions.items() if v == "relai_work:begin"],
                         [12, 30, 112, 114, 192, 194, 302, 322, 350, 352, 440])
        fail = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        def deny(body):
            SMOKE["require_withheld_reply"]({"result": {"isError": True, "structuredContent": body}}, "work-begin")
        deny(fail)
        for name in ("work_id", "plan", "modeAcknowledgement", "epoch", "owner", "workspaceBinding", "dispatchReceipt"):
            with self.assertRaises(RuntimeError):
                deny({**fail, name: {}})

    def test_work_completion_only_scopes_the_loop_issuer(self):
        calls = []

        def call(number, method, params, **options):
            calls.append(number)
            args = params["arguments"]
            self.assertEqual((method, params["name"]), ("tools/call", "relai_work"))
            if number == 352:
                self.assertEqual(args["workspace"], SMOKE["PROJECT_ALIAS"])
            else:
                self.assertNotIn("workspace", args)
            if number in (350, 352):
                self.assertIs(options.get("canonical"), True)
                return {"structuredContent": {"ok": True, "work_id": str(number),
                                              **({"workspace": args["workspace"]} if number == 352 else {})}}
            self.assertEqual(args["work_id"], "350" if number == 351 else "352")
            if options.get("admitted") is False or options.get("refusal"):
                return
            self.assertTrue(options["canonical"])
            return {"structuredContent": {
                "ok": True, "work_id": args["work_id"], "completionSource": "relai_work:" + args["action"],
                "completionKnown": number != 353, "duplicate": number == 355, "summary": "Committed once",
                "endReason": "loop_iteration" if number == 353 else "explicit_completion",
                "iterationCompleted": number == 353, "iterationCount": 1,
            }}

        SMOKE["prove_selected_deb_completion"](call, None, None)
        self.assertEqual(calls, [350, 351, 352, 356, 357, 353, 354, 355])

    def test_ui_start_interrupted_stage_is_bounded_and_never_a_dispatch(self):
        observe = SMOKE["ui_start_interrupted_stage"]
        marker = b"RELAI_DEB_UI_START_INTERRUPTED="
        self.assertIsNone(observe(b"raw exception\nRELAI_DEB_READ_DISPATCH=end\n"))
        self.assertEqual(observe(marker + b"0\n"), "admitted")
        self.assertEqual(observe(marker + b"012345\n"), "page-created")
        for payload in (marker + b"invalid\n", marker + b"012345", marker + b"01235\n",
                        marker + b"012\n" + marker + b"0123\n", marker + b"012 secret\n",
                        marker + b"012\r\n"):
            self.assertEqual(observe(payload), "unverified")
        self.assertIsNone(observe(marker + b"012\n" + b"x" * SMOKE["READ_LOG_LIMIT"]))
        self.assertEqual(SMOKE["private_read_dispatches"](marker + b"012\nRELAI_DEB_READ_DISPATCH=end\n"), [])

    def test_ui_http_timeout_reports_only_fixed_proof_probe_and_phase(self):
        request = SMOKE["local_service_request"]
        probes = {
            521: "start", 610: "start", 611: "start",
            520: "stop", 523: "stop", 524: "stop", 528: "stop", 529: "stop",
            550: "viewport", 558: "viewport", 559: "viewport",
            620: "interact", 628: "interact", 629: "interact",
            632: "console", 633: "console", 635: "console", 636: "console", 637: "console",
            630: "network", 631: "network", 638: "network", 639: "network",
            570: "snapshot", 578: "snapshot", 579: "snapshot",
            580: "reload", 588: "reload", 589: "reload",
            590: "screenshot", 598: "screenshot", 599: "screenshot",
            600: "navigate", 608: "navigate", 609: "navigate",
        }
        self.assertEqual(SMOKE["UI_PROOF_HTTP_PROBES"], probes)
        self.assertEqual((SMOKE["CLOSE_TIMEOUT_S"], SMOKE["DRAIN_TIMEOUT_S"]), (15, 8))
        self.assertIn("wait_owned_desktop(process, timeout=115)",
                      inspect.getsource(SMOKE["supervise_owned_desktop"]))
        source = inspect.getsource(SMOKE["prove_selected_deb_ui_stop"])
        self.assertEqual(source.count("ui_proof=True"), len(probes))
        raw = TimeoutError("untrusted output; never report")
        for probe, action in probes.items():
            self.assertRegex(source, rf"call\({probe},[^\n]+ui_proof=True(?:, ui_start_timeout=timeout_observation, ui_start_launch=launch)?\)")
            base = {"jsonrpc": "2.0", "id": probe, "method": "tools/call", "params": {
                "name": "relai_ui", "arguments": {"action": action, "work_id": "synthetic-private-test"}}}
            for phase, chain in (("send-request", "request"), ("response-headers", "getresponse"),
                                 ("response-body", "getresponse.return_value.read")):
                stream = mock.Mock()
                stream.configure_mock(**{f"{chain}.side_effect": raw})
                factory = mock.Mock(return_value=stream)
                with self.subTest(probe=probe, phase=phase), mock.patch.dict(request.__globals__, HTTPConnection=factory):
                    observe = mock.Mock(side_effect=lambda: stream.close.assert_not_called())
                    with self.assertRaises(TimeoutError) as captured:
                        request("POST", "/mcp", token="synthetic-secret", payload=base, ui_proof=True,
                                ui_start_timeout=observe)
                    self.assertEqual(str(captured.exception), f"Installed UI fixture #{probe} timed out (phase={phase}).")
                    self.assertTrue(captured.exception.__suppress_context__)
                    factory.assert_called_once_with(SMOKE["LOOPBACK"], SMOKE["SERVICE_PORT"],
                                                    timeout=25 if probe == 521 else 5)
                    self.assertEqual(observe.call_count, 1 if probe == 521 else 0)
                    stream.close.assert_called_once_with()
        start = {"jsonrpc": "2.0", "id": 521, "method": "tools/call", "params": {
            "name": "relai_ui", "arguments": {"action": "start"}}}
        stream = mock.Mock()
        stream.getresponse.return_value.status = 200
        stream.getresponse.return_value.read.return_value = b'{"ok":true}'
        factory, observe = mock.Mock(return_value=stream), mock.Mock()
        with mock.patch.dict(request.__globals__, HTTPConnection=factory):
            self.assertEqual(request("POST", "/mcp", token="synthetic-secret", payload=start, ui_proof=True,
                                     ui_start_timeout=observe), (200, b'{"ok":true}'))
            observe.assert_not_called()
            factory.assert_called_once_with(SMOKE["LOOPBACK"], SMOKE["SERVICE_PORT"], timeout=25)
            stream.request.assert_called_once()
            self.assertEqual(json.loads(stream.request.call_args.kwargs["body"]), start)
            self.assertEqual(stream.request.call_args.kwargs["headers"]["Authorization"], "Bearer synthetic-secret")
            stream.getresponse.return_value.read.assert_called_once_with(262145)
            stream.close.assert_called_once_with()
        stream = mock.Mock()
        stream.request.side_effect = raw
        for opt_in, other in ((False, start), (True, {**start, "id": 510}),
                              (True, {**start, "id": "521"}),
                              (True, {**start, "params": {"name": "relai_ui", "arguments": {"action": "stop"}}}),
                              (True, {**start, "params": {"name": "relai_browser", "arguments": {"action": "start"}}})):
            factory = mock.Mock(return_value=stream)
            observe = mock.Mock()
            with mock.patch.dict(request.__globals__, HTTPConnection=factory):
                with self.assertRaises(TimeoutError) as captured:
                    request("POST", "/mcp", payload=other, ui_proof=opt_in, ui_start_timeout=observe)
                self.assertIs(captured.exception, raw)
                factory.assert_called_once_with(SMOKE["LOOPBACK"], SMOKE["SERVICE_PORT"], timeout=5)
                observe.assert_not_called()
        self.assertIn('seen = "yes" if page.visits else "no"', source)
        self.assertIn('RELAI_INSTALLED_DEB_UI_START_TIMEOUT=inert-document-observed:{seen}', source)
        self.assertIn('owned-chrome-live:{chrome}', source)
        self.assertEqual(source.count('ui_start_timeout=timeout_observation'), 1)
        self.assertLess(source.index('call(521,'), source.index('page.shutdown()'))

    def test_ui_start_timeout_chrome_status_requires_same_verified_parent_and_bounded_child(self):
        status = SMOKE["ui_start_timeout_chrome_status"]
        prior = {"3"}
        owner = (7, 15)
        for identities, reports, expected in (
                ([owner, owner], [], "no"),
                ([owner, owner], [(12, (9, 17), Path("/tmp/local-fixture"))], "yes"),
                ([owner, owner], [None, None], "unverified"),
                ([(7, 16)], [], "unverified"),
                ([owner, (7, 16)], [], "unverified"),
                ([owner], RuntimeError("untrusted diagnostic"), "unverified")):
            inventory = mock.Mock()
            if isinstance(reports, Exception):
                inventory.side_effect = reports
            else:
                inventory.return_value = reports
            with mock.patch.dict(status.__globals__, process_identity=mock.Mock(side_effect=identities),
                                 owned_ui_browser_children=inventory):
                self.assertEqual(status(9, owner, prior), expected)
            if identities[0] == owner:
                inventory.assert_called_once_with(9, prior, timeout_sample=True)
            else:
                inventory.assert_not_called()

    def test_ui_start_custody_refusals_are_fixed_and_fail_closed(self):
        check = SMOKE["ui_browser_profile_refusal"]
        collect = SMOKE["owned_ui_browser_children"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            profile = root / "playwright_chromiumdev_profile-A1b2C3"
            profile.mkdir()
            other = root / "unrelated"
            other.mkdir()
            bad_root = other / profile.name
            bad_root.mkdir()
            link = root / "leaf-link"
            link.symlink_to(profile, target_is_directory=True)
            alias = root / "root-alias"
            alias.symlink_to(other, target_is_directory=True)
            via_alias = alias / profile.name
            flags = [b"--headless", b"--remote-debugging-pipe", b"discarded-argv-sentinel"]
            owned = (47, 155)
            with mock.patch.object(tempfile, "gettempdir", return_value=str(root)):
                for ident, args, dirs, last, wanted in (
                        ((9, 0), [], [], None, "parent"),
                        (owned, flags[1:], [], None, "headless"),
                        (owned, flags[:1], [], None, "debug-pipe"),
                        (owned, flags, [], None, "profile-arity"),
                        (owned, flags, [profile, profile], None, "profile-arity"),
                        (owned, flags, [root / "absent"], None, "profile-directory"),
                        (owned, flags, [link], None, "profile-canonical"),
                        (owned, flags, [bad_root], None, "profile-root"),
                        (owned, flags, [other], None, "profile-name"),
                        (owned, flags, [profile], (47, 156), "identity-recheck"),
                        (owned, flags, [profile], owned, None)):
                    sample = mock.Mock(return_value=last)
                    with self.subTest(reason=wanted):
                        self.assertEqual(check(47, ident, args, dirs, sample, timeout_sample=False), wanted)
                        self.assertEqual(sample.call_count, int(last is not None))

            with mock.patch.object(tempfile, "gettempdir", return_value=str(alias)), \
                 mock.patch.dict(os.environ, {"TMPDIR": str(alias)}):
                sample = mock.Mock()
                self.assertEqual(check(47, owned, flags, [via_alias], sample, timeout_sample=False),
                                 "profile-root-alias")
                self.assertEqual(check(47, owned, flags, [via_alias], sample, timeout_sample=True),
                                 "profile-canonical")
                sample.assert_not_called()
                with mock.patch.object(Path, "resolve", side_effect=RuntimeError("discarded-path-sentinel")):
                    self.assertFalse(SMOKE["ui_browser_profile_root_alias"](via_alias, bad_root))

            # Use only synthetic process metadata. An ignored pre-existing
            # child and an unrelated new executable never acquire custody.
            proc = root / "processes"
            (proc / "97").mkdir(parents=True)
            (proc / "98").mkdir()
            wrong = proc / "98" / "exe"
            wrong.write_bytes(b"not-chrome")
            with mock.patch.dict(collect.__globals__,
                                 Path=lambda value: proc if value == "/proc" else Path(value),
                                 direct_children=lambda _: {"97", "98"}):
                self.assertEqual(collect(47, {"97"}), [])
                argv = proc / "97" / "cmdline"
                argv.write_bytes(b"discarded-argv-sentinel\0")
                original_resolve = Path.resolve
                def resolve(path, *args, **kwargs):
                    if path == proc / "97" / "exe":
                        return Path("/opt/google/chrome/chrome")
                    return original_resolve(path, *args, **kwargs)
                with mock.patch.object(Path, "resolve", resolve), \
                     mock.patch.dict(collect.__globals__, process_identity=lambda _: owned):
                    with self.assertRaisesRegex(RuntimeError, r"\(check=headless; argv=unverified\)\.$") as denied:
                        collect(47, set())
                    self.assertNotIn(str(root), str(denied.exception))
                    self.assertNotIn("discarded-argv-sentinel", str(denied.exception))

        source = inspect.getsource(SMOKE["verify_ui_launch_custody"])
        self.assertIn("check=no-verified-child", source)
        self.assertIn("check=multiple-verified-children", source)


    def test_ui_start_headless_argv_shape_is_bounded_and_never_qualifies(self):
        shape = SMOKE["ui_browser_headless_argv_shape"]
        prefix = b"/opt/google/chrome/chrome"
        pipe = b"--remote-debugging-pipe"
        profile = b"--user-data-dir=private-path-sentinel"
        for flags, wanted in (
                ((b"--headless=new", pipe, profile), "mode=new-token, role=untyped, pipe=one, profile=one"),
                ((b"--headless=old",), "mode=old-token, role=untyped, pipe=absent, profile=absent"),
                ((b"--headless=false",), "mode=disable-token, role=untyped, pipe=absent, profile=absent"),
                ((b"--disable-headless",), "mode=disable-token, role=untyped, pipe=absent, profile=absent"),
                ((b"--headless=private-mode-sentinel",), "mode=unrecognized, role=untyped, pipe=absent, profile=absent"),
                ((b"--headless=new", b"--headless=new"), "mode=ambiguous, role=untyped, pipe=absent, profile=absent"),
                ((b"--headless=new", b"--headless=0"), "mode=ambiguous, role=untyped, pipe=absent, profile=absent"),
                ((b"--version",), "mode=absent, role=version-probe, pipe=absent, profile=absent"),
                ((b"--type=private-child-sentinel",), "mode=absent, role=typed-child, pipe=absent, profile=absent"),
                ((b"--product-version", b"--type=renderer"), "mode=absent, role=ambiguous, pipe=absent, profile=absent"),
                ((pipe, pipe, profile, profile), "mode=absent, role=untyped, pipe=multiple, profile=multiple"),
                ((b"--", b"--headless=new", profile), "mode=absent, role=untyped, pipe=absent, profile=absent")):
            with self.subTest(flags=flags):
                result = shape(b"\0".join((prefix, *flags)) + b"\0")
                self.assertEqual(result, "; argv=nul-vector, " + wanted)
                self.assertNotIn("sentinel", result)
        self.assertEqual(shape(b" ".join((prefix, b"--headless", pipe, profile)) + b"\0"),
                         "; argv=flattened-title, mode=literal, role=untyped, pipe=one, profile=one")
        self.assertEqual(shape(b"x" * (16 * 1024 + 1)), "; argv=over-limit")
        for payload in (b"", b"\0\0"):
            self.assertEqual(shape(payload), "; argv=empty-argv")
        for payload in (b"argv-sentinel-full", prefix + b"\0\0--headless=new\0",
                        prefix + b"\0x" * 256, prefix + b" --headless\r"):
            self.assertEqual(shape(payload), "; argv=unverified")

        custody = SMOKE["ui_browser_profile_refusal"]
        for args in ([prefix, b"--headless=new", pipe, profile],
                     [b" ".join((prefix, b"--headless", pipe, profile))]):
            recheck = mock.Mock()
            self.assertEqual(custody(47, (47, 155), args, [], recheck, timeout_sample=False), "headless")
            recheck.assert_not_called()


    def test_ui_start_launch_header_is_scoped_to_the_authenticated_fixture(self):
        request = SMOKE["local_service_request"]
        nonce, digest = "a" * 32, "b" * 64
        start = {"jsonrpc": "2.0", "id": 521, "method": "tools/call", "params": {
            "name": "relai_ui", "arguments": {"action": "start"}}}
        for valid, token, payload, received, expected in (
                (True, "fixture", start, [digest], digest),
                (True, "fixture", start, [digest, digest], None),
                (True, "fixture", start, ["bad"], None),
                (False, "fixture", start, [digest], None),
                (True, None, start, [digest], None),
                (True, "fixture", {**start, "id": 558}, [digest], None)):
            stream = mock.Mock()
            response = stream.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{}'
            response.headers.get_all.return_value = received
            launch = {"nonce": nonce}
            with mock.patch.dict(request.__globals__, HTTPConnection=lambda *a, **b: stream):
                self.assertEqual(request("POST", "/mcp", token=token, payload=payload, ui_proof=valid,
                                         ui_start_launch=launch), (200, b'{}'))
            qualified = valid and token is not None and payload["id"] == 521
            self.assertEqual(stream.request.call_args.kwargs["headers"].get(SMOKE["UI_START_LAUNCH_NONCE"]),
                             nonce if qualified else None)
            self.assertEqual(launch.get("digest"), expected)
            self.assertEqual(response.headers.get_all.call_count, int(qualified))
            stream.close.assert_called_once_with()

    def test_headed_browser_start_launch_header_only_for_exact_probe(self):
        request = SMOKE["local_service_request"]
        nonce, digest = "a" * 32, "b" * 64
        start = {"jsonrpc": "2.0", "id": 644, "method": "tools/call", "params": {
            "name": "relai_browser", "arguments": {"action": "start", "work_id": "work",
                "workspace": SMOKE["PROJECT_ALIAS"], "profile": "ephemeral", "url": "http://127.0.0.1:4040/first"}}}
        for token, probe, received, expected in (
                ("fixture", 644, [digest], digest), ("fixture", 644, [digest, digest], None),
                ("fixture", 644, ["malformed"], None), ("fixture", 521, [digest], None), (None, 644, [digest], None)):
            stream = mock.Mock()
            response = stream.getresponse.return_value
            response.status = 200
            response.read.return_value = b"{}"
            response.headers.get_all.return_value = received
            launch = {"nonce": nonce}
            with mock.patch.dict(request.__globals__, HTTPConnection=lambda *a, **b: stream):
                request("POST", "/mcp", token=token, payload={**start, "id": probe}, browser_start_launch=launch)
            headers = stream.request.call_args.kwargs["headers"]
            qualified = token is not None and probe == 644
            self.assertEqual(headers.get(SMOKE["BROWSER_START_LAUNCH_NONCE"]), nonce if qualified else None)
            self.assertNotIn(SMOKE["UI_START_LAUNCH_NONCE"], headers)
            self.assertEqual(launch.get("digest"), expected)
            if qualified:
                response.headers.get_all.assert_called_once_with(SMOKE["BROWSER_START_LAUNCH_HEADER"], [])
            else:
                response.headers.get_all.assert_not_called()
        for key, value in (("url", "http://127.0.0.1:4040/other"), ("profile", "persistent"), ("work_id", "")):
            args = {**start["params"]["arguments"], key: value}
            with self.assertRaisesRegex(RuntimeError, "Invalid disposable Browser launch challenge"):
                request("POST", "/mcp", token="fixture", payload={**start, "params": {**start["params"], "arguments": args}},
                        browser_start_launch={"nonce": nonce})

    def test_ui_start_custody_joins_nonce_pid_epoch_and_profile_inode(self):
        verify = SMOKE["verify_ui_launch_custody"]
        signed = SMOKE["ui_launch_digest"]
        with tempfile.TemporaryDirectory() as tmp:
            test_dir = Path(tmp).resolve()
            root = test_dir / "profiles"
            root.mkdir()
            profile = root / "playwright_chromiumdev_profile-A1b2C3"
            profile.mkdir(mode=0o700)
            processes = test_dir / "proc"
            proc = processes / "52"
            proc.mkdir(parents=True)
            shadow = processes / "53"
            shadow.mkdir()
            image = test_dir / "chrome"
            image.write_bytes(b"mocked Chrome inode")
            (proc / "exe").symlink_to(image)
            (shadow / "exe").symlink_to(image)
            command = proc / "cmdline"
            command.write_bytes(b"/opt/google/chrome/chrome --headless --remote-debugging-pipe\0")
            children = {"52"}
            parent = (20, 170)
            child = (47, 709)
            nonce, sid = "a" * 32, "ui_" + "b" * 32
            leaf = profile.lstat()
            pin = root.stat()
            launch = {"nonce": nonce, "digest": signed(nonce, sid, 47, 52, 709, image.stat(), pin, profile.name, leaf)}
            original_resolve = Path.resolve
            def resolve(path, *args, **kwargs):
                if path in (proc / "exe", shadow / "exe"):
                    return Path("/opt/google/chrome/chrome")
                return original_resolve(path, *args, **kwargs)
            with mock.patch.object(Path, "resolve", resolve), \
                 mock.patch.object(tempfile, "gettempdir", return_value=str(root)), \
                 mock.patch.dict(verify.__globals__, Path=lambda path: processes if path == "/proc" else Path(path),
                                 process_identity=lambda pid: parent if pid == 47 else child,
                                 direct_children=lambda _: children):
                def run(witness=launch, actual_sid=sid, old=(), owner=parent):
                    return verify(47, owner, set(), root, pin, set(old), image.stat(), actual_sid, witness)
                self.assertEqual(run(), (52, child, profile, leaf))
                browser = "browser_" + "b" * 32
                headed = {"nonce": nonce, "digest": signed(nonce, browser, 47, 52, 709, image.stat(), pin,
                                                           profile.name, leaf, browser=True)}
                def headed_run(witness=headed, caller=browser):
                    return verify(47, parent, set(), root, pin, set(), image.stat(), caller, witness, browser=True)
                command.write_bytes(b"/opt/google/chrome/chrome rewritten title without switches\0")
                self.assertEqual(headed_run(), (52, child, profile, leaf))
                wrong_domain = signed(nonce, browser, 47, 52, 709, image.stat(), pin, profile.name, leaf)
                for witness, caller in ((launch, sid), (launch, browser), ({"nonce": nonce}, browser),
                                        ({**headed, "digest": wrong_domain}, browser),
                                        ({**headed, "nonce": "d" * 32}, browser),
                                        (headed, "browser_" + "e" * 32)):
                    with self.assertRaises(RuntimeError):
                        headed_run(witness, caller)
                command.write_bytes(b"/other/chrome --remote-debugging-pipe\0")
                with self.assertRaisesRegex(RuntimeError, "Unexpected live"):
                    headed_run()
                flags = [b"/opt/google/chrome/chrome", b"--remote-debugging-pipe",
                         b"--user-data-dir=" + os.fsencode(profile)]
                command.write_bytes(b"\0".join(flags) + b"\0")
                self.assertEqual(headed_run(), (52, child, profile, leaf))
                for invalid in ([*flags, b"--headless"], [flags[0], flags[2]],
                                [*flags[:2], b"--user-data-dir=/wrong"]):
                    command.write_bytes(b"\0".join(invalid) + b"\0")
                    with self.assertRaises(RuntimeError):
                        headed_run()
                command.write_bytes(b"/opt/google/chrome/chrome --headless --remote-debugging-pipe\0")
                broken = mock.Mock(side_effect=RuntimeError("synthetic-private-path"))
                with mock.patch.object(Path, "resolve", broken), \
                     self.assertRaisesRegex(RuntimeError, "^Installed UI launch custody observation was interrupted.$") as error:
                    run()
                self.assertNotIn("synthetic-private-path", str(error.exception))
                for witness, actual_sid, old, owner in (
                        ({"nonce": nonce}, sid, (), parent),
                        ({**launch, "nonce": "c" * 32}, sid, (), parent),
                        ({**launch, "digest": "d" * 64}, sid, (), parent),
                        (launch, "ui_" + "e" * 32, (), parent),
                        (launch, sid, (profile.name,), parent),
                        (launch, sid, (), (20, 171))):
                    with self.assertRaises(RuntimeError):
                        run(witness, actual_sid, old, owner)
                for wrong in ((48, 709), (47, 710)):
                    child = wrong
                    with self.assertRaises(RuntimeError):
                        run()
                child = (47, 709)
                children.add("53")
                with self.assertRaisesRegex(RuntimeError, "multiple-verified-children"):
                    run()
                children.remove("53")
                children.clear()
                children.add("53")
                with self.assertRaisesRegex(RuntimeError, "witness did not match"):
                    run()
                children.clear()
                children.add("52")
                raw = [b"/usr/bin/google-chrome", b"--headless", b"--remote-debugging-pipe",
                       b"--user-data-dir=" + os.fsencode(profile)]
                command.write_bytes(b"\0".join(raw) + b"\0")
                self.assertEqual(run(), (52, child, profile, leaf))
                command.write_bytes(b"\0".join([raw[0], b"--headless=false", *raw[2:]]) + b"\0")
                with self.assertRaisesRegex(RuntimeError, "argv disagreed"):
                    run()
                command.write_bytes(b"/opt/google/chrome/chrome --headless\0")
                profile.rename(test_dir / "stale-profile")
                profile.mkdir(mode=0o700)
                with self.assertRaisesRegex(RuntimeError, "witness did not match"):
                    run()


    def test_ui_stop_must_follow_begin_and_require_clean_owner_loss(self):
        source = inspect.getsource(SMOKE["prove_selected_deb_read"])
        self.assertLess(source.index("prove_selected_deb_begin(call,"), source.index("prove_selected_deb_ui_stop(call,"))
        withheld = SMOKE["require_withheld_reply"]
        failure = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        proof = inspect.getsource(SMOKE["prove_selected_deb_ui_stop"])
        self.assertLess(proof.index("call(550,"), proof.index("call(620,"))
        self.assertLess(proof.index("call(628,"), proof.index("call(620,"))
        self.assertLess(proof.index("call(629,"), proof.index("call(620,"))
        self.assertLess(proof.index("call(620,"), proof.index("call(570,"))
        self.assertLess(proof.index("call(570,"), proof.index("call(580,"))
        self.assertLess(proof.index("call(580,"), proof.index("call(590,"))
        self.assertLess(proof.index("call(590,"), proof.index("call(600,"))
        self.assertLess(proof.index("call(600,"), proof.index("call(520,"))
        self.assertLess(proof.index("call(609,"), proof.index("call(600,"))
        self.assertLess(proof.index("call(637,"), proof.index("call(632,"))
        self.assertLess(proof.index("call(632,"), proof.index("call(633,"))
        for previous, following in ((633, 638), (638, 639), (639, 630), (630, 631), (631, 520)):
            self.assertLess(proof.index(f"call({previous},"), proof.index(f"call({following},"))
        withheld({"result": {"isError": True, "structuredContent": failure}}, "ui-console")
        for key in ("consoleEntries", "count", "cleared", "url"):
            with self.assertRaises(RuntimeError):
                withheld({"result": {"isError": True, "structuredContent": {**failure, key: "private"}}}, "ui-console")
        withheld({"result": {"isError": True, "structuredContent": failure}}, "ui-interact")
        for key in ["target", "interaction", "input", "key", "selectValue", "state"]:
            with self.assertRaises(RuntimeError):
                withheld({"result": {"isError": True, "structuredContent": {**failure, key: "must not escape"}}}, "ui-interact")
        withheld({"result": {"isError": True, "structuredContent": failure}}, "ui-navigate")
        for field in ("sessionId", "status", "statusCode", "title", "url", "ordinal",
                      "route", "routeFacts", "timeoutMs", "profile", "browserEngine", "image"):
            with self.assertRaises(RuntimeError):
                withheld({"result": {"isError": True, "structuredContent": {**failure, field: "unexpected"}}},
                         "ui-navigate")
        self.assertLess(proof.index("call(599,"), proof.index("call(590,"))
        withheld({"result": {"isError": True, "structuredContent": failure}}, "ui-screenshot")
        for field in ("sessionId", "image", "viewport", "url", "title", "ordinal", "fullPage", "profile", "browserEngine"):
            with self.assertRaises(RuntimeError):
                withheld({"result": {"isError": True, "structuredContent": {**failure, field: "unexpected"}}},
                         "ui-screenshot")
        with self.assertRaises(RuntimeError):
            withheld({"result": {"isError": True, "structuredContent": failure,
                                 "content": [{"type": "image"}]}}, "ui-screenshot")
        self.assertLess(proof.index("call(589,"), proof.index("call(580,"))
        withheld({"result": {"isError": True, "structuredContent": failure}}, "ui-reload")
        for field in ("sessionId", "status", "statusCode", "url", "title", "ordinal", "timeoutMs", "profile", "browserEngine"):
            with self.assertRaises(RuntimeError):
                withheld({"result": {"isError": True, "structuredContent": {**failure, field: "unexpected"}}}, "ui-reload")
        withheld({"result": {"isError": True, "structuredContent": failure}}, "ui-snapshot")
        for field in ("sessionId", "url", "title", "snapshot", "truncated", "ordinal", "units", "maxUnits",
                      "suffix", "browserEngine"):
            with self.assertRaises(RuntimeError):
                withheld({"result": {"isError": True, "structuredContent": {**failure, field: "unexpected"}}}, "ui-snapshot")
        withheld({"result": {"isError": True, "structuredContent": failure}}, "ui-viewport")
        for field in ("sessionId", "status", "ordinal", "browserEngine", "url", "closeFailed", "viewport", "width", "height"):
            with self.assertRaises(RuntimeError):
                withheld({"result": {"isError": True, "structuredContent": {**failure, field: "unexpected"}}}, "ui-viewport")
        withheld({"result": {"isError": True, "structuredContent": failure}}, "ui-stop")
        for field in ("sessionId", "status", "ordinal", "browserEngine", "url", "closeFailed"):
            with self.assertRaises(RuntimeError):
                withheld({"result": {"isError": True, "structuredContent": {**failure, field: "unexpected"}}}, "ui-stop")

    def test_computer_revoke_reuses_the_live_approve_member_and_exact_refusals(self):
        from contextlib import nullcontext

        prove = SMOKE["prove_selected_deb_computer_approve"]
        suite_calls = []
        def tool(name, args):
            return {"name": name, "arguments": {"workspace": SMOKE["PROJECT_ALIAS"], **args}}

        def call(number, method, params, **control):
            self.assertEqual(method, "tools/call")
            self.assertEqual(params["name"], "relai_computer")
            args = params["arguments"]
            suite_calls.append((number, args, control))
            if number not in (530, 536):
                return {}
            app = " ".join(args["app"].lower().split())
            approved = number == 530
            return {"structuredContent": {"ok": True, "workspace": args["workspace"], "action": args["action"],
                    "platform": "linux", "app": app, "approved": approved,
                    **({"tier": "full", "approvedApps": [app]} if approved else {})}}

        with mock.patch.dict(prove.__globals__, disposable_computer_stop_policy=lambda *_: nullcontext(),
                             withheld_deb_owner=lambda *_: nullcontext(), WITHHELD_OBSERVER_ORIGIN=object()), \
                mock.patch("sys.stdout", io.StringIO()):
            prove(call, tool, object(), object(), 1, object())
        self.assertEqual([number for number, _, _ in suite_calls], [532, 534, 530, 533, 535, 536])
        self.assertEqual([control for _, _, control in suite_calls],
                         [{"admitted": False}, {"refusal": "computer-approve-app"}, {"canonical": True},
                          {"admitted": False}, {"refusal": "computer-revoke-app"}, {"canonical": True}])
        self.assertEqual([args for _, args, _ in suite_calls[:3]], [suite_calls[2][1]] * 3)
        self.assertEqual([args for _, args, _ in suite_calls[3:]], [suite_calls[5][1]] * 3)
        self.assertEqual(suite_calls[2][1]["app"], suite_calls[5][1]["app"])

    def test_installed_context_cannot_reuse_a_snapshot_or_return_work_when_withheld(self):
        # Synthetic receipt rows are already sorted. Check the live fixture's
        # call sites too: a merge can move Context ahead of an older issuer.
        source = inspect.getsource(SMOKE["prove_selected_deb_read"])
        sites = {
            "relai_work:goal_pause": source.index("prove_selected_deb_goal_pause(call,"),
            "relai_browser:status": source.index("for number, scope in ((340,"),
            "relai_ui:stop": source.index("prove_selected_deb_ui_stop(call,"),
            "relai_computer:status": source.index("for number, scope in ((200,"),
            "relai_computer:stop": source.index("prove_selected_deb_computer_stop(call,"),
            "relai_computer:approve_app": source.index("prove_selected_deb_computer_approve(call,"),
            "relai_computer:revoke_app": source.index("prove_selected_deb_computer_approve(call,"),
            "relai_work:context": source.index("context = call(210,"),
            "relai_inspect:symbol": source.index("for body in inspect_bodies(220,"),
            "relai_inspect:definition": source.index("for body in inspect_bodies(290,"),
            "relai_inspect:impact": source.index("for body in inspect_bodies(380,"),
            "relai_inspect:implementation": source.index("for body in inspect_bodies(310,"),
            "relai_inspect:trace": source.index("for body in inspect_bodies(370,"),
            "relai_inspect:related": source.index("for body in inspect_bodies(390,"),
            "relai_inspect:architecture": source.index("for body in inspect_bodies(420,"),
            "relai_search:semantic": source.index("for body in inspect_bodies(430,"),
            "relai_inspect:audit": source.index("for body in inspect_bodies(410,"),
            "relai_inspect:hover": source.index("for body in inspect_bodies(260,"),
            "relai_work:stop": source.index("prove_selected_deb_stop(call,"),
            "relai_work:finish": source.index("prove_selected_deb_completion(call,"),
            "relai_inspect:references": source.index("for body in inspect_bodies(270,"),
            "relai_work:cancel": source.index("prove_selected_deb_cancel(call,"),
        }
        scheduled = [self.actions[n] for n in sorted(self.actions) if self.actions[n] in sites]
        self.assertEqual(list(dict.fromkeys(scheduled)), sorted(sites, key=sites.get))
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:context"], [210])
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "context")
        for key in ("title", "bootstrap", "activeRelatedWork", "recoveredTask", "manifestContents"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent":
                    {**fail["structuredContent"], key: {}}}}, "context")

    def test_installed_edit_withheld_cannot_report_payload_plan_or_effect(self):
        body = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        def verify(**values):
            SMOKE["require_withheld_reply"]({"result": {"isError": True, "structuredContent": {**body, **values}}}, "edit")
        verify()
        verify(mutationEffect="none")
        for field in ("content", "plannerPath", "changedFiles", "possibleChangedFiles", "writeId",
                      "recipes", "editOpen", "editPrepare", "changed", "mutationEffect"):
            with self.assertRaises(RuntimeError):
                verify(**{field: "applied"})

    def test_installed_finish_and_complete_need_distinct_dispatches_and_bodyless_denials(self):
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        for action, numbers in (("finish", [351, 353]), ("complete", [354, 355])):
            self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:" + action], numbers)
            SMOKE["require_withheld_reply"]({"result": fail}, "work-" + action)
            for key in ("completionKnown", "completionSource", "iterationCompleted", "finishRequest", "finishFacts",
                        "processCleanup", "duplicate"):
                with self.assertRaises(RuntimeError):
                    SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent":
                        {**fail["structuredContent"], key: {}}}}, "work-" + action)

    def test_explicit_work_complete_failure_only_reports_allowlisted_error_facts(self):
        check = SMOKE["require_installed_work_complete_result"]
        check({"isError": False, "structuredContent": {"ok": True}})
        check({"structuredContent": {"ok": True}})
        for result, diagnostic in (
            (None, "shape=malformed-result"),
            ({"isError": True}, "shape=missing-error-body"),
            ({"isError": True, "structuredContent": ["PRIVATE"]}, "shape=missing-error-body"),
            ({"isError": True, "structuredContent": {"error": "PRIVATE", "errorCode": "GOAL_STATE_CHANGED"}},
             "shape=tool-error, code=GOAL_STATE_CHANGED"),
            ({"isError": True, "structuredContent": {"work_id": "PRIVATE", "errorCode": "GOAL_STATE_CHANGED\nPRIVATE"}},
             "shape=tool-error, code=unknown"),
            ({"isError": True, "structuredContent": {"errorCode": {"PRIVATE": True}}},
             "shape=tool-error, code=unknown"),
        ):
            with self.subTest(diagnostic=diagnostic):
                with self.assertRaisesRegex(RuntimeError, r"request 354 .* \(" + diagnostic + r"\)$") as caught:
                    check(result)
                self.assertNotIn("PRIVATE", str(caught.exception))

    def test_installed_stop_requires_active_target_and_open_duplicate_without_a_withheld_body(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:stop"], [250, 251])
        self.assertNotIn(252, self.actions)
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "work-stop")
        for key in ("stoppedOperationIds", "stoppedOperationCount", "duplicate", "stopReceipt", "stopRequest"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent":
                    {**fail["structuredContent"], key: {}}}}, "work-stop")

    def test_installed_cancel_requires_dedicated_receipts_and_denies_cleanup_on_loss(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:cancel"], [320, 321])
        self.assertEqual(self.actions[322], "relai_work:begin")
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "work-cancel")
        for key in ("cancelledAt", "terminalReason", "processCleanup", "duplicate", "stopRequest", "stopReceipt"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent":
                    {**fail["structuredContent"], key: {}}}}, "work-cancel")

    def test_installed_plan_requires_replace_and_noop_without_a_withheld_body(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:plan"], [170, 171])
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "plan")
        for key in ("task", "plan", "completionKnown"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent": {
                    **fail["structuredContent"], key: {}}}}, "plan")

    def test_installed_hover_withholding_discloses_no_slots_or_provider_text(self):
        withheld = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        check({"result": {"isError": True, "structuredContent": withheld}}, "inspect-hover")
        for name in ("hover", "intelligence", "definitions", "fallbackResultKind", "providerStatus"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**withheld, name: []}}}, "inspect-hover")
        with self.assertRaises(RuntimeError):
            check({"result": {"isError": True, "structuredContent": withheld,
                              "content": [{"type": "text", "text": "function relaiInstalledSymbol(): number"}]}},
                  "inspect-hover")

    def test_installed_symbol_withholding_discloses_no_rows_or_graph_metadata(self):
        withheld = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        check({"result": {"isError": True, "structuredContent": withheld}}, "inspect-symbol")
        for name in ("definitions", "references", "definitionCount", "callCount", "index", "symbol"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**withheld, name: []}}}, "inspect-symbol")

    def test_installed_trace_withholding_discloses_no_rows_or_graph_metadata(self):
        withheld = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        check({"result": {"isError": True, "structuredContent": withheld}}, "inspect-trace")
        for name in ("definitions", "references", "directCallers", "index", "symbol", "summary", "indirectImpact",
                     "definitionPaths", "recommendedReadOrder", "relatedSymbols", "intelligence", "importEdges"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**withheld, name: []}}}, "inspect-trace")

    def test_installed_impact_withheld_never_returns_connectivity_or_command_rows(self):
        withheld = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        check({"result": {"isError": True, "structuredContent": withheld}}, "inspect-impact")
        for name in ("definitions", "references", "referenceCount", "calls", "seeds", "impactedPaths",
                     "impactedPathCount", "affectedTests", "importEdges", "index", "intelligence", "validationCommands"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**withheld, name: []}}}, "inspect-impact")

    def test_installed_references_withholding_never_exposes_provider_or_index_rows(self):
        withheld = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        check({"result": {"isError": True, "structuredContent": withheld}}, "inspect-references")
        for name in ("items", "definitions", "callCount", "matchCount", "referenceCount", "index", "intelligence"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**withheld, name: []}}}, "inspect-references")
        for text in ("installed-symbol.js", "relaiInstalledSymbol"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": withheld,
                                  "content": [{"type": "text", "text": text}]}}, "inspect-references")

    def test_related_withheld_never_exposes_ranking_or_snippets(self):
        denied = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        check({"result": {"isError": True, "structuredContent": denied}}, "inspect-related")
        for key in ("files", "snippets", "strategy", "index", "matchCount", "retrieval", "intelligence"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**denied, key: []}}}, "inspect-related")
        for text in ("tree-sitter", "installed-symbol.js"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": denied,
                                  "content": [{"type": "text", "text": text}]}}, "inspect-related")

    def test_semantic_denial_does_not_return_ranked_or_index_data(self):
        denied = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        check({"result": {"isError": True, "structuredContent": denied}}, "search-semantic")
        for key in ("results", "positions", "index", "retrieval", "strategy", "fingerprint"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**denied, key: []}}}, "search-semantic")

    def test_audit_withheld_never_exposes_private_readiness(self):
        denied = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        check({"result": {"isError": True, "structuredContent": denied}}, "inspect-audit")
        for key in ("modules", "index", "architecture", "entryPoints", "summary", "hotspots", "intelligence",
                    "readiness", "diagnosticCommands"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**denied, key: []}}}, "inspect-audit")
        for text in ("audit-fast", "make:Doctor", "installed-symbol.js"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": denied,
                                  "content": [{"type": "text", "text": text}]}}, "inspect-audit")

    def test_architecture_withheld_never_exposes_graph_or_summary(self):
        denied = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        check({"result": {"isError": True, "structuredContent": denied}}, "inspect-architecture")
        for key in ("modules", "index", "architecture", "entryPoints", "summary", "hotspots", "intelligence"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**denied, key: []}}}, "inspect-architecture")
        for text in ("bounded-file-graph", "installed-symbol.js"):
            with self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": denied,
                                  "content": [{"type": "text", "text": text}]}}, "inspect-architecture")

    def test_installed_location_lists_withheld_never_expose_locations_or_session(self):
        withheld = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        check = SMOKE["require_withheld_reply"]
        for kind in ("inspect-definition", "inspect-implementation"):
            check({"result": {"isError": True, "structuredContent": withheld}}, kind)
            for name in ("implementations", "implementationCount", "definitions", "definitionCount", "nativeDefinitions",
                         "index", "intelligence",
                         "fallbackResultKind", "symbol", "providerStatus"):
                with self.assertRaises(RuntimeError):
                    check({"result": {"isError": True, "structuredContent": {**withheld, name: []}}}, kind)
            for text in ("typescript-native", "installed-symbol.js"):
                with self.assertRaises(RuntimeError):
                    check({"result": {"isError": True, "structuredContent": withheld,
                                      "content": [{"type": "text", "text": text}]}}, kind)

    def test_installed_status_requires_every_observation_and_bodyless_refusal(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:status"],
                         [17, 31, 33, 43, 65, 83, 92, 100, 103, 122, 140, 141, 142, 152, 181, 221, 261, 271, 275, 291, 311, 371, 381, 391, 411, 421, 431])
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "status")
        for name in ("task", "backgroundOperation", "backgroundOperations", "operationCursor", "workspaceAliases"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent": {
                    **fail["structuredContent"], name: {}}}}, "status")

    def test_process_start_denials_never_replay_the_issuer(self):
        prove = SMOKE["prove_selected_deb_process_read"]
        observed = {}

        def tool(name, args):
            return {"name": name, "arguments": {"workspace": SMOKE["PROJECT_ALIAS"], **args}}

        def call(number, method, params, **options):
            if number in (73, 498, 499):
                observed[number] = (method, copy.deepcopy(params), options)
                if number == 499:
                    raise StopIteration
            if number == 74:
                data = observed[73][1]["arguments"]["input"]
                return {"structuredContent": {"processId": "fixture", "status": "running", "metadataRevision": "r1",
                        "workspace": SMOKE["PROJECT_ALIAS"], "stderr": {"nextOffset": 0},
                        "stdout": {"text": data[:1000], "nextOffset": 1000, "truncated": True, "totalBytes": len(data)}}}
            return {"structuredContent": {"status": "stopped", "terminationConfirmed": True, "duplicate": False}}

        with tempfile.TemporaryDirectory() as root, mock.patch.dict(prove.__globals__,
                WITHHELD_OBSERVER_ORIGIN="fixture", withheld_deb_owner=mock.MagicMock(),
                deb_started_process=mock.Mock(return_value=("fixture", True))):
            (Path(root) / "processes").mkdir()
            with self.assertRaises(StopIteration):
                prove(call, tool, "work", 0, None, Path(root))
        issuer = observed[73][1]
        self.assertEqual(observed[73], ("tools/call", issuer, {"canonical": True}))
        self.assertEqual(issuer["arguments"]["startupWaitMs"], 600)
        denied = tool("relai_process", {**issuer["arguments"], "startupWaitMs": 601})
        self.assertEqual(observed[498], ("tools/call", denied, {"admitted": False}))
        self.assertEqual(observed[499], ("tools/call", denied, {"refusal": "process-start"}))

    def test_stop_policy_touches_only_the_empty_fixture_and_restores_inode_after_failure(self):
        control = SMOKE["disposable_computer_stop_policy"]
        for saved in (False, True):
            prefix = "relai-linux-deb-proof-" if saved else "relai-ci-installed-"
            with tempfile.TemporaryDirectory(prefix=prefix) as root:
                base = Path(root).resolve()
                home = base / "home" if saved else base
                project = base / ("saved-project" if saved else "isolated-project")
                project.mkdir(mode=0o700)
                state = home / ".rel-ai-mcp"
                state.mkdir(mode=0o700, parents=True)
                file = state / "config.json"
                config = {"version": 7, "workspaces": {SMOKE["PROJECT_ALIAS"]: {"path": str(project)}}}
                if saved:
                    config.update(stateDir=str(state), telemetry={"usageReportingEnabled": False,
                                                                 "diagnosticsEnabled": False, "endpoint": ""})
                else:
                    config.update(projectAccess={"directFilesystem": True})
                original = json.dumps(config).encode()
                file.write_bytes(original)
                file.chmod(0o600)
                prior = file.stat()
                with mock.patch.dict(control.__globals__, time=mock.Mock()), self.assertRaises(InterruptedError):
                    with control(state, project):
                        self.assertEqual(json.loads(file.read_bytes()),
                                         {**config, "computerControl": {"enabled": True, "approvedApps": []}})
                        raise InterruptedError
                self.assertTrue(os.path.samestat(prior, file.lstat()))
                self.assertEqual(file.lstat().st_nlink, 1)
                self.assertEqual(file.read_bytes(), original)
                file.write_text(json.dumps({**config, "extra": True}))
                with self.assertRaises(RuntimeError):
                    with control(state, project):
                        self.fail("unexpected profile was modified")

    def test_workspace_queue_alias_is_sequential_and_restores_the_one_workspace_profile(self):
        queue = SMOKE["disposable_workspace_queue_alias"]
        stop = SMOKE["disposable_computer_stop_policy"]
        primary_alias, queue_alias = SMOKE["PROJECT_ALIAS"], SMOKE["QUEUE_ALIAS"]
        for lifecycle in ("fresh", "upgrade"):
            saved = lifecycle == "upgrade"
            prefix = "relai-linux-deb-proof-" if saved else "relai-ci-installed-"
            with self.subTest(lifecycle=lifecycle), tempfile.TemporaryDirectory(prefix=prefix) as root:
                base = Path(root).resolve()
                project = base / ("saved-project" if saved else "isolated-project")
                project.mkdir(mode=0o700)
                primary = {primary_alias: {"path": str(project)}}
                if saved:
                    home, state, before_profile = UPGRADE["seed_profile"](base, workspaces=primary)
                else:
                    home, state = base, base / ".rel-ai-mcp"
                    state.mkdir(mode=0o700)
                    file = state / "config.json"
                    file.write_text(json.dumps({"version": 7, "workspaces": primary,
                                                "projectAccess": {"directFilesystem": True}}))
                    file.chmod(0o600)
                file = state / "config.json"
                original = file.read_bytes()
                prior = file.stat()
                env = {"HOME": str(home)}

                def restored():
                    self.assertTrue(os.path.samestat(prior, file.lstat()))
                    self.assertEqual(file.lstat().st_nlink, 1)
                    self.assertEqual(file.lstat().st_mode, prior.st_mode)
                    self.assertEqual(file.read_bytes(), original)
                    if saved:
                        UPGRADE["require_profile_unchanged"](state, before_profile, "Sequential Workspace Queue")

                with mock.patch.dict(stop.__wrapped__.__globals__, time=mock.Mock()):
                    with stop(state, project):
                        self.assertEqual(json.loads(file.read_bytes())["workspaces"], primary)
                    restored()
                    with socket.socket() as listening:
                        listening.bind(("127.0.0.1", 0))
                        listening.listen()
                        port = listening.getsockname()[1]
                        with mock.patch.dict(queue.__wrapped__.__globals__, SERVICE_PORT=port):
                            with self.assertRaisesRegex(RuntimeError, "fixed local service port was not closed"):
                                with queue(home, env, project, lifecycle):
                                    self.fail("the queue changed a profile while the prior owner was listening")
                        restored()

                    with mock.patch.dict(queue.__wrapped__.__globals__, SERVICE_PORT=port):
                        with queue(home, env, project, lifecycle):
                            both = {**primary, queue_alias: {"path": str(project)}}
                            self.assertEqual(json.loads(file.read_bytes()),
                                             {**json.loads(original), "workspaces": both})
                            self.assertFalse(os.path.samestat(prior, file.lstat()))
                            self.assertEqual(file.lstat().st_nlink, 1)
                            # Reproduce the exact hosted failure if this
                            # queue-only fixture escapes into Computer Stop.
                            with self.assertRaisesRegex(RuntimeError, "Computer Stop requires the unmodified synthetic profile"):
                                with stop(state, project):
                                    self.fail("Computer Stop accepted the queue-only alias")
                        restored()

                        with self.assertRaises(InterruptedError):
                            with queue(home, env, project, lifecycle):
                                raise InterruptedError("synthetic queue proof abort")
                        restored()
                    with stop(state, project):
                        self.assertEqual(json.loads(file.read_bytes())["workspaces"], primary)
                    restored()

    def test_process_start_accepts_inline_or_one_exact_live_result_only(self):
        check = SMOKE["deb_started_process"]
        alias, work = SMOKE["PROJECT_ALIAS"], "fixture-work"
        process, operation = "proc_" + "p" * 32, "fallback_" + str(uuid.uuid4())
        started = {"ok": True, "operationId": operation, "processId": process, "pid": 987,
                   "workspace": alias, "workSessionId": work,
                   "status": "running", "kind": "interactive", "lifecycle": "task", "reused": False}
        pending = {"ok": True, "workspace": alias, "status": "running", "operationId": operation}
        row = {"operationId": operation, "tool": "relai_process", "workspace": alias, "status": "completed",
               "resultSource": "live", "resultAvailable": True, "resultTruncated": False, "result": started}
        value = {"ok": True, "operationId": operation, "workspace": {"alias": alias}, "backgroundOperation": row}
        call = mock.Mock(return_value={"structuredContent": value})

        def tool(name, args):
            return {"name": name, "arguments": {"workspace": alias, **args}}

        self.assertEqual(check(call, tool, work, started), (process, False))
        for bad in (None, "fallback_" + "x" * 32, operation.upper(), operation + "-other"):
            for source in (started, pending):
                with self.subTest(operation=bad), self.assertRaises(RuntimeError):
                    check(call, tool, work, {**source, "operationId": bad})
        with self.assertRaises(RuntimeError):
            check(call, tool, work, {k: v for k, v in started.items() if k != "operationId"})
        for bad in ({"operationId": "foreign"}, {"workspace": "other"}, {"work_id": "other"},
                    {"processId": None}, {"ok": False}, {"status": "completed"}, {"pid": 42}):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                check(call, tool, work, {**pending, **bad})
        call.assert_not_called()
        self.assertEqual(check(call, tool, work, pending), (process, True))
        call.assert_called_once_with(104, "tools/call", tool("relai_work", {
            "action": "result", "operationId": operation, "waitMs": 5000, "maxResponseBytes": 65536,
        }), canonical=True)
        for layer, bad in (
            (value, {"operationId": "foreign", "workspace": {"alias": "other"}, "truncated": True}),
            (row, {"operationId": "foreign", "workspace": "other", "work_id": "other", "tool": "relai_exec",
                   "status": "running", "resultSource": "retained", "resultTruncated": True, "isError": True,
                   "resultAvailable": False, "result": None, "retrievalInterrupted": True}),
            (started, {"operationId": "fallback_" + str(uuid.uuid4()), "processId": "guess",
                       "workSessionId": "other", "workspace": "other", "pid": False,
                       "status": "stopped", "kind": "service", "lifecycle": "persistent", "reused": True,
                       "canArchiveRecovery": False}),
        ):
            for key, replacement in bad.items():
                with self.subTest(key=key), mock.patch.dict(layer, {key: replacement}), self.assertRaises(RuntimeError):
                    check(call, tool, work, pending)

    @unittest.skipUnless(sys.platform.startswith("linux") and Path("/usr/bin/echo").is_file(),
                         "requires the Linux process descriptor interface and an inert ELF")
    def test_commit_witnesses_latch_live_fds_but_require_verified_bytes_and_close(self):
        witness_files = SMOKE["ActionWitnessFiles"]
        stamp = SMOKE["executable_witness_stamp"]
        assert_units = SMOKE["require_action_unit_witness"]
        owner, key = {(101, 1): True}, (102, 1)
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch) / "inert-commit-witness"
            body = b"bounded guest witness"
            path.write_bytes(body)
            expected = hashlib.sha256(body).hexdigest()
            for mode in ("exact", "changed", "wrong-digest"):
                with self.subTest(mode=mode):
                    path.write_bytes(body)
                    files = witness_files(1)
                    units, launch_fds = {}, {}
                    with path.open("rb") as fd:
                        files.capture(fd, stamp(os.fstat(fd.fileno())), units, key, launch_fds, b"private")
                        held_fd = files.files[0][0].fileno()
                        self.assertEqual(units, {key: None})
                        self.assertEqual(launch_fds, {})
                        with self.assertRaisesRegex(RuntimeError, "bounded live guest witness slots"):
                            files.capture(fd, stamp(os.fstat(fd.fileno())), units, (103, 1), None, b"private")
                    try:
                        # A captured descriptor alone is not an approved witness
                        # even if the exact HTTP request reports success.
                        status = json.dumps({"id": 480, "result": {"isError": False, "structuredContent": {
                            "ok": True, "private": "must-not-be-printed"}}}).encode()
                        with self.assertRaisesRegex(RuntimeError, "probe=480.*verified=0.*response=tool-success") as err:
                            assert_units(owner, units, True, "Commit witness", commit_probe=(480, 200, status))
                        self.assertNotIn("must-not-be-printed", str(err.exception))
                        self.assertNotIn(str(key), str(err.exception))
                        if mode == "changed":
                            file_stat = path.stat()
                            os.utime(path, ns=(file_stat.st_atime_ns, file_stat.st_mtime_ns + 1000000))
                        files.verify(("0" * 64) if mode == "wrong-digest" else expected)
                        self.assertEqual(units, {key: mode == "exact"})
                        self.assertEqual(launch_fds, {key: b"private"} if mode == "exact" else {})
                        if mode == "exact":
                            assert_units(owner, units, True, "Commit witness")
                        else:
                            with self.assertRaises(RuntimeError):
                                assert_units(owner, units, True, "Commit witness")
                    finally:
                        files.close()
                    with self.assertRaises(OSError):
                        os.fstat(held_fd)

    def test_commit_witness_failure_keeps_missing_extra_duplicate_and_overlap_distinct(self):
        check = SMOKE["require_action_unit_witness"]
        key, owner = (7, 1), {(9, 1): True}
        for units, counts in (
            ({}, "observed=0, verified=0, duplicate=false, overlap=false"),
            ({key: True}, "observed=1, verified=1, duplicate=false, overlap=false"),
            ({key: True, (7, 2): True}, "observed=2, verified=2, duplicate=true, overlap=false"),
            ({key: True, (9, 1): True}, "observed=2, verified=2, duplicate=false, overlap=true"),
            ({key: True, (8, 1): True, (10, 1): True}, "observed=3, verified=3, duplicate=false, overlap=false"),
        ):
            with self.subTest(counts=counts), self.assertRaisesRegex(RuntimeError, counts):
                check(owner, units, True, "Commit witness", unit_count=2, commit_probe=(481, 503, b"private"))
        check(owner, {key: True, (8, 1): True}, True, "Commit witness", unit_count=2)

    @staticmethod
    def blocked_child(args):
        # Hold only the inert local ELF, not the production action.
        reader, writer = os.pipe()
        os.set_blocking(writer, False)
        try:
            while True:
                os.write(writer, b"x" * 4096)
        except BlockingIOError:
            pass
        os.set_blocking(writer, True)
        try:
            return subprocess.Popen(args, stdout=writer, stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL), reader
        except BaseException:
            os.close(reader)
            raise
        finally:
            os.close(writer)

    @unittest.skipUnless(sys.platform.startswith("linux") and Path("/usr/bin/echo").is_file(),
                         "requires the Linux process descriptor interface and an inert ELF")
    def test_armed_sampler_pins_short_work_owners_before_the_next_thread_index(self):
        observe = SMOKE["observe_owned_read_child"]
        require_witness = SMOKE["require_action_child_witnesses"]
        node = os.getpid()
        with Path("/usr/bin/echo").open("rb") as elf:
            pin, pin_hash = os.fstat(elf.fileno()), hashlib.file_digest(elf, "sha256").hexdigest()
            argv = [f"/proc/{node}/fd/{elf.fileno()}", "--installed-mcp-action", "authenticated-http"]
            # The actual child exits as soon as the next thread's index is
            # read. Eager set collection deterministically misses it. Fake
            # only task enumeration, not the PID, argv, executable or digest.
            for probe, mode in ((181, "eager"), (181, "status"), (262, "result"),
                                (262, "bad-hash"), (262, "late-error"),
                                (262, "prior"), (262, "extra")):
                with self.subTest(probe=probe, mode=mode):
                    child, reader = self.blocked_child(argv)
                    key = (child.pid, SMOKE["process_identity"](child.pid)[1])
                    # A stale PID at a different start tick may not mask
                    # the new child; an exact pre-existing identity must.
                    prior = (key,) if mode == "prior" else ((child.pid, key[1] - 1),)
                    extra = self.blocked_child(argv) if mode == "extra" else None
                    seen = {}
                    files = None if mode == "eager" else SMOKE["ActionWitnessFiles"](2)
                    tasks = [Path("first"), Path("second")]

                    def index(path):
                        if path == tasks[0] / "children":
                            return f"{child.pid} {child.pid}"  # duplicate index entry, one identity
                        self.assertEqual(path, tasks[1] / "children")
                        os.read(reader, 8192)
                        self.assertEqual(child.wait(timeout=2), 0)
                        if mode == "late-error":
                            raise PermissionError("late index error")
                        return str(extra[0].pid) if extra else ""

                    try:
                        with mock.patch.object(Path, "iterdir", return_value=tasks), \
                                mock.patch.object(Path, "read_text", index):
                            if mode == "late-error":
                                with self.assertRaisesRegex(PermissionError, "late index error"):
                                    observe(node, pin, pin_hash, seen, prior_children=prior, witness_files=files)
                            else:
                                observe(node, pin, pin_hash, seen, prior_children=prior, witness_files=files)
                        self.assertEqual(child.returncode, 0)
                        if mode in ("eager", "prior"):
                            self.assertEqual(seen, {})
                            with self.assertRaisesRegex(RuntimeError, "shape=zero"):
                                require_witness(seen, 1, probe)
                        elif extra:
                            files.verify(pin_hash)
                            self.assertEqual({pid for pid, _ in seen}, {child.pid, extra[0].pid})
                            with self.assertRaisesRegex(RuntimeError, "shape=extra,"):
                                require_witness(seen, 1, probe, status=200)
                        else:
                            self.assertEqual(seen, {key: None})
                            self.assertEqual(len(files.files), 1)
                            with self.assertRaisesRegex(RuntimeError, "shape=wrong"):
                                require_witness(seen, 1, probe)
                            if mode != "late-error":
                                files.verify("0" * 64 if mode == "bad-hash" else pin_hash)
                                if mode == "bad-hash":
                                    with self.assertRaisesRegex(RuntimeError, "shape=wrong"):
                                        require_witness(seen, 1, probe)
                                else:
                                    require_witness(seen, 1, probe)
                    finally:
                        if files is not None:
                            files.close()
                        for process, read_fd in [(child, reader)] + ([extra] if extra else []):
                            if process.poll() is None:
                                process.kill()
                                process.wait(timeout=2)
                            os.close(read_fd)

    @unittest.skipUnless(sys.platform.startswith("linux") and hasattr(os, "pidfd_open")
                         and Path("/usr/bin/echo").is_file(), "requires Linux pidfds and an inert ELF")
    def test_short_work_owner_retains_live_executable_across_trailing_exit(self):
        from time import monotonic

        observe = SMOKE["observe_owned_read_child"]
        require_witness = SMOKE["require_action_child_witnesses"]
        node = os.getpid()
        with Path("/usr/bin/echo").open("rb") as elf:
            pin, pin_hash = os.fstat(elf.fileno()), hashlib.file_digest(elf, "sha256").hexdigest()
            argv = [f"/proc/{node}/fd/{elf.fileno()}", "--installed-mcp-action", "authenticated-http"]
            for mode in ("exit-before-open", "exit-after-open", "unbound-exit-after-open",
                         "live-missing-stat", "live-denied-stat", "live-malformed-stat", "live-changed-stat"):
                with self.subTest(mode=mode):
                    process, reader = self.blocked_child(argv)
                    key = (process.pid, SMOKE["process_identity"](process.pid)[1])
                    files = None if mode.startswith("unbound-") else SMOKE["ActionWitnessFiles"](2)
                    sample = {}
                    original_open = Path.open
                    original_read = Path.read_bytes
                    attempted = False

                    def exit_fixture():
                        os.read(reader, 8192)
                        self.assertEqual(process.wait(timeout=2), 0)

                    def open_then_exit(path, *args, **kwargs):
                        nonlocal attempted
                        if path.name != "exe":
                            return original_open(path, *args, **kwargs)
                        attempted = True
                        if mode == "exit-before-open":
                            exit_fixture()
                            return original_open(path, *args, **kwargs)
                        held = original_open(path, *args, **kwargs)
                        try:
                            if not mode.startswith("live-"):
                                exit_fixture()
                        except BaseException:
                            held.close()
                            raise
                        return held

                    def read_identity(path):
                        if attempted and path.name == "stat":
                            if mode == "live-missing-stat":
                                raise FileNotFoundError
                            if mode == "live-denied-stat":
                                raise PermissionError
                            if mode == "live-malformed-stat":
                                return b"malformed"
                            if mode == "live-changed-stat":
                                prefix, sep, suffix = original_read(path).rpartition(b") ")
                                fields = suffix.split()
                                fields[1] = str(node + 1).encode()
                                return prefix + sep + b" ".join(fields)
                        return original_read(path)

                    try:
                        # Popen may return before proc publishes argv. Wait
                        # for the exact fixture to be observable while its
                        # output pipe still holds the actual child alive.
                        argv_bytes = b"\0".join(os.fsencode(arg) for arg in argv) + b"\0"
                        cmdline = Path(f"/proc/{process.pid}/cmdline")
                        deadline = monotonic() + 2
                        while cmdline.read_bytes() != argv_bytes:
                            self.assertIsNone(process.poll())
                            self.assertLess(monotonic(), deadline)
                            os.sched_yield()
                        with mock.patch.object(Path, "open", open_then_exit), mock.patch.object(
                            Path, "read_bytes", read_identity,
                        ), mock.patch.dict(observe.__globals__, iter_direct_children=lambda _: iter([str(process.pid)]),
                                           direct_children=lambda _: {str(process.pid)}):
                            if mode == "live-missing-stat":
                                # A live process losing access to stat is not
                                # the specific late-exit boundary.
                                with self.assertRaisesRegex(RuntimeError, "before verified exit"):
                                    observe(node, pin, pin_hash, sample, witness_files=files)
                            elif mode == "live-denied-stat":
                                with self.assertRaisesRegex(RuntimeError, "stat could not be read"):
                                    observe(node, pin, pin_hash, sample, witness_files=files)
                            elif mode == "live-malformed-stat":
                                with self.assertRaisesRegex(RuntimeError, "stat was malformed"):
                                    observe(node, pin, pin_hash, sample, witness_files=files)
                            else:
                                observe(node, pin, pin_hash, sample, witness_files=files)
                        self.assertTrue(attempted)
                        self.assertEqual(process.returncode, None if mode.startswith("live-") else 0)
                        if mode == "exit-after-open":
                            self.assertEqual(sample, {key: None})
                            with self.assertRaisesRegex(RuntimeError, "shape=wrong"):
                                require_witness(sample, 1, 261)
                            files.verify(pin_hash)
                            require_witness(sample, 1, 261)
                        else:
                            self.assertEqual(sample, {})
                            with self.assertRaisesRegex(RuntimeError, "shape=zero"):
                                require_witness(sample, 1, 261)
                    finally:
                        if files is not None:
                            files.close()
                        if process.poll() is None:
                            process.kill()
                            process.wait(timeout=2)
                        os.close(reader)

    def test_armed_sampler_requires_new_exact_live_children_for_status_and_result(self):
        from threading import Event

        observe = SMOKE["observe_owned_read_child"]
        request = SMOKE["request_with_action_observation"]
        preflight = SMOKE["preexisting_action_children"]
        require_witness = SMOKE["require_action_child_witnesses"]
        node = os.getpid()
        with Path("/usr/bin/echo").open("rb") as elf:
            pin, pin_hash = os.fstat(elf.fileno()), hashlib.file_digest(elf, "sha256").hexdigest()
            argv = [f"/proc/{node}/fd/{elf.fileno()}", "--installed-mcp-action", "authenticated-http"]

            blocked_child = self.blocked_child
            previous, previous_reader = blocked_child(argv)
            known = {str(previous.pid)}
            enumerate_children = SMOKE["direct_children"]
            if not Path(f"/proc/{node}/task/{node}/children").exists():
                # Some executor kernels omit the proc children index. The
                # test supplies only its own known disposable candidates;
                # live parent/start, argv, executable fstat and hash stay real.
                enumerate_children = lambda _parent: set(known)
            try:
                with mock.patch.dict(preflight.__globals__, direct_children=enumerate_children):
                    # Test the forbid pin with inert echo as a stand-in. The
                    # real fixture uses the measured /usr/bin/git inode.
                    legacy, legacy_reader = blocked_child(["/usr/bin/echo", "inert Git stand-in"])
                    known.add(str(legacy.pid))
                    try:
                        original = (previous.pid, SMOKE["process_identity"](previous.pid)[1])
                        with self.assertRaisesRegex(RuntimeError, "launched directly by installed Node"):
                            observe(node, pin, pin_hash, {}, forbidden_direct_git=pin,
                                    prior_children=(original,))
                    finally:
                        legacy.kill()
                        legacy.wait(timeout=2)
                        os.close(legacy_reader)
                        known.discard(str(legacy.pid))
                    # Only the admitted Commit probe's independent Work status v1 may run directly.
                    # Draft refs and effects remain forbidden even on success.
                    hardened = ["/usr/bin/echo", "-c", "core.hooksPath=/inert", "-c", "core.fsmonitor=false",
                                "-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false", "-c", "push.gpgSign=false"]
                    status_v2 = ["--no-optional-locks", "status", "--porcelain=v2", "-z", "--branch",
                                 "--untracked-files=normal"]
                    status_v1 = [*status_v2[:2], "--porcelain=v1", *status_v2[3:]]
                    draft_explicit = ["rev-parse", "--revs-only", "--end-of-options", "HEAD~1^{commit}", "HEAD^{commit}"]
                    draft_inferred = [*draft_explicit[:-1], "main^{commit}"]
                    draft_branch = ["rev-parse", "--abbrev-ref", "HEAD"]
                    allowed = {
                        480: (status_v1,),
                        481: (status_v1,),
                    }
                    for args in (status_v1, status_v2, [*status_v1, "--ignored"],
                                 [*status_v1[:-1], "--untracked-files=all"],
                                 [*status_v2, "--", ":(literal)private-fixture.txt"],
                                 [*status_v1[:-1], "--untracked-files=all", "--", ":(literal)private-fixture.txt"],
                                 draft_explicit, draft_inferred, draft_branch, [*draft_explicit, "--"],
                                 ["diff", "a...b"], ["diff", "--name-only", "-z", "a...b"],
                                 ["remote"], ["remote", "get-url", "--push", "--all", "origin"],
                                 ["remote", "get-url", "--push", "--all", "other"],
                                 ["push", "origin", "fixture"], ["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
                                 ["rev-parse", "--verify", "--quiet", "refs/heads/main"],
                                 ["rev-parse", "--verify", "--quiet", "refs/remotes/origin/branch^{commit}"],
                                 ["rev-parse", "--verify", "HEAD"], ["commit", "-m", "inert"]):
                        direct, reader = blocked_child([*hardened, *args])
                        known.add(str(direct.pid))
                        try:
                            observed = {}
                            for probe in (None, 330, 331, 332, 338, 339, 480, 481, 482, 485, 486, 487, 488, 489, 490, 496, 497):
                                with self.subTest(git_probe=probe, accepted_observation=args in allowed.get(probe, ())):
                                    if args in allowed.get(probe, ()):
                                        observe(node, pin, pin_hash, observed, forbidden_direct_git=pin,
                                                prior_children=(original,), fixed_git_probe=probe)
                                        self.assertEqual(observed, {})
                                    else:
                                        with self.assertRaisesRegex(RuntimeError, "launched directly by installed Node") as refusal:
                                            observe(node, pin, pin_hash, observed, forbidden_direct_git=pin,
                                                    prior_children=(original,), fixed_git_probe=probe)
                                        reason = str(refusal.exception)
                                        if probe is not None:
                                            self.assertIn(f"Probe #{probe}.", reason)
                                        self.assertNotIn("private-fixture.txt", reason)
                                        self.assertNotIn("core.hooksPath", reason)
                            transitioning = (
                                ([(480, None, None, {"exe": 3, "argv": 2})] if args == status_v1 else [])
                                + ([(330, "launched directly", [*hardened, *draft_explicit], {"exe": 2, "argv": 1}),
                                    (338, "launched directly", None, {"exe": 2, "argv": 1})]
                                   if args == draft_explicit else [])
                                + ([(331, "launched directly", None, {"exe": 2, "argv": 1})]
                                   if args == draft_branch else [])
                            )
                            for probe, rejection, inherited, expected_samples in transitioning:
                                with self.subTest(exec_transition_probe=probe, rejection=rejection):
                                    # Keep real PID/start and post-exec inode/argv.
                                    # On the rejection test the stale inherited argv
                                    # is itself allowlisted, so re-reading is mandatory.
                                    probe_exe = Path(f"/proc/{direct.pid}/exe")
                                    probe_argv = probe_exe.with_name("cmdline")
                                    parent_exe = Path(sys.executable).stat()
                                    orig_stat, orig_read = Path.stat, Path.read_bytes
                                    samples = {"exe": 0, "argv": 0}
                                    inherited_bytes = (b"\0".join(map(os.fsencode, inherited)) + b"\0"
                                                       if inherited else b"node\0inherited-fixture-argv\0")

                                    def sampled_stat(file, *pos, **kwargs):
                                        if file == probe_exe:
                                            samples["exe"] += 1
                                            if samples["exe"] == 1:
                                                return parent_exe
                                        return orig_stat(file, *pos, **kwargs)

                                    def sampled_read(file):
                                        if file == probe_argv:
                                            samples["argv"] += 1
                                            if samples["argv"] == 1:
                                                return inherited_bytes
                                        return orig_read(file)

                                    with mock.patch.object(Path, "stat", sampled_stat), mock.patch.object(Path, "read_bytes", sampled_read):
                                        if rejection is None:
                                            observe(node, pin, pin_hash, observed, forbidden_direct_git=pin,
                                                    prior_children=(original,), fixed_git_probe=probe)
                                        else:
                                            with self.assertRaisesRegex(RuntimeError, rejection) as refusal:
                                                observe(node, pin, pin_hash, observed, forbidden_direct_git=pin,
                                                        prior_children=(original,), fixed_git_probe=probe)
                                            reason = str(refusal.exception)
                                            self.assertIn(f"Probe #{probe}.", reason)
                                            for private in ("a...b", "HEAD~1", "core.hooksPath", "inherited-fixture-argv"):
                                                self.assertNotIn(private, reason)
                                    self.assertEqual(samples, expected_samples)
                                    self.assertEqual(observed, {})
                            if args in (status_v1, ["remote", "get-url", "--push", "--all", "origin"],
                                        ["rev-parse", "--verify", "HEAD"], ["push", "origin", "fixture"]):
                                # Keep real child identity: only its argument
                                # read simulates the kernel exec window.
                                exe = Path(f"/proc/{direct.pid}/exe")
                                cmdline = exe.with_name("cmdline")
                                orig_read, orig_stat = Path.read_bytes, Path.stat
                                for probe, blanks, mode, count, rejection in (
                                    (480, 2, None, 3, None if args in allowed[480] else "non-status"),
                                    (480, 30, None, 25, "argv-unavailable"),
                                    (480, 0, None, 1, None if args in allowed[480] else "non-status"),
                                    (480, 1, "exit", 2, "argv-unavailable"),
                                    (480, 1, "replace", 2, "changed while sampled"),
                                    (480, 0, "malformed", 1, "argv-malformed"),
                                    (480, 0, "nul-only", 1, "hardening-mismatch"),
                                    (490, 1, None, 0, "launched directly"),
                                    (497, 1, None, 0, "launched directly"),
                                ):
                                    with self.subTest(git_probe=probe, blanks=blanks, mode=mode,
                                                      expected_reads=count, rejection=rejection):
                                        reads = 0

                                        def sampled_read(file):
                                            nonlocal reads
                                            if file == cmdline:
                                                reads += 1
                                                if mode == "exit" and reads > blanks:
                                                    raise FileNotFoundError
                                                if reads <= blanks:
                                                    return b""
                                                if mode == "malformed":
                                                    return orig_read(file)[:-1]
                                                if mode == "nul-only":
                                                    return b"\0"
                                            return orig_read(file)

                                        def sampled_stat(file, *pos, **kwargs):
                                            if file == exe and mode == "replace" and reads > blanks:
                                                return orig_stat(Path(sys.executable))
                                            return orig_stat(file, *pos, **kwargs)

                                        combined = dict(forbidden_direct_git=pin, prior_children=(original,),
                                                        fixed_git_probe=probe)
                                        with mock.patch.object(Path, "read_bytes", sampled_read), mock.patch.object(Path, "stat", sampled_stat):
                                            if rejection is None:
                                                observe(node, pin, pin_hash, observed, **combined)
                                            else:
                                                with self.assertRaisesRegex(RuntimeError, rejection) as refusal:
                                                    observe(node, pin, pin_hash, observed, **combined)
                                                self.assertNotIn("fixture", str(refusal.exception))
                                                self.assertNotIn("core.hooksPath", str(refusal.exception))
                                        self.assertEqual(reads, count)
                                        self.assertEqual(observed, {})
                        finally:
                            direct.kill()
                            direct.wait(timeout=2)
                            os.close(reader)
                            known.discard(str(direct.pid))
                with mock.patch.dict(preflight.__globals__, direct_children=enumerate_children):
                    ignored = preflight(node)
                old_identity = (previous.pid, SMOKE["process_identity"](previous.pid)[1])
                self.assertIn(old_identity, ignored)
                for probe, argv_rows, expected, shape in (
                    (43, [argv], 1, None), (432, [argv], 1, None), (250, [argv], 1, None),
                    (121, [argv, [*argv, "--exec-stdio"]], 1, None),
                    (330, [argv] + [[*argv, "--exec-stdio"]] * 4, 1, None),
                    (331, [argv] + [[*argv, "--exec-stdio"]] * 5, 1, None),
                    (480, [argv] + [[*argv, "--exec-stdio"]] * 3, 1, None),
                    (481, [argv] + [[*argv, "--exec-stdio"]] * 11, 1, None),
                    (485, [argv] + [[*argv, "--exec-stdio"]] * 3, 1, None),
                    (490, [argv] + [[*argv, "--exec-stdio"]] * 8, 1, None),
                    (432, [], 1, "zero"), (432, [[*argv, "--wrong-turn"]], 1, "wrong"),
                    (432, [argv, argv], 1, "extra"), (432, [argv, argv], 2, None),
                    (432, [argv], 0, "extra"), (432, [], 0, None),
                ):
                    with self.subTest(probe=probe, launches=len(argv_rows), expected=expected, shape=shape):
                        witnessed = {}
                        diagnostic_units = {} if probe in (121, 330, 331, 480, 481, 485, 490) else None
                        pending_exec = old_identity if probe == 250 else None
                        ready = Event()
                        success = (200, json.dumps({"id": probe, "result": {
                            "isError": False, "structuredContent": {"ok": True},
                        }}).encode())

                        def send():
                            children = []
                            try:
                                for args in argv_rows:
                                    child, reader = blocked_child(args)
                                    children.append((child, reader))
                                    known.add(str(child.pid))
                                if children:
                                    self.assertTrue(ready.wait(2), "armed sampler missed a live fixture child")
                                    for child, reader in children:
                                        os.read(reader, 8192)
                                        self.assertEqual(child.wait(timeout=2), 0)
                                return success
                            finally:
                                for child, reader in children:
                                    if child.poll() is None:
                                        child.kill()
                                        child.wait(timeout=2)
                                    os.close(reader)
                                    known.discard(str(child.pid))

                        def sample():
                            with mock.patch.dict(observe.__globals__, direct_children=enumerate_children):
                                observe(node, pin, pin_hash, witnessed,
                                        prior_children=() if pending_exec is not None else ignored,
                                        pending_exec=pending_exec, diagnostic_units=diagnostic_units)
                            if len(witnessed) + len(diagnostic_units or ()) >= len(argv_rows):
                                ready.set()

                        status, response = request(send, sample, witnessed, expected_owners=expected,
                                                   diagnostic_units=diagnostic_units,
                                                   unit_count={330: 4, 331: 5, 480: 3, 481: 11, 485: 3, 490: 8}.get(probe, 1))
                        self.assertEqual((status, response), success)
                        self.assertNotIn(old_identity, witnessed)
                        if diagnostic_units is not None:
                            SMOKE["require_action_unit_witness"](witnessed, diagnostic_units, True,
                                "Wrong live unit witness", unit_count={330: 4, 331: 5, 480: 3, 481: 11, 485: 3, 490: 8}.get(probe, 1))
                        if shape is None:
                            require_witness(witnessed, expected, probe, status=status, response=response)
                        else:
                            with self.assertRaisesRegex(RuntimeError, f"probe={probe}.*shape={shape}, response=tool-success"):
                                require_witness(witnessed, expected, probe, status=status, response=response)
            finally:
                previous.kill()
                previous.wait(timeout=2)
                os.close(previous_reader)

    def test_armed_sampler_takes_a_trailing_scan_even_if_response_already_completed(self):
        request = SMOKE["request_with_action_observation"]
        for expected in (0, 1, 2):
            pool, future, sample = mock.MagicMock(), mock.Mock(), mock.Mock()
            pool.__enter__.return_value = pool
            pool.submit.return_value = future
            future.done.return_value = True
            future.result.return_value = (200, b"")
            with mock.patch.dict(request.__globals__, ThreadPoolExecutor=lambda max_workers: pool):
                self.assertEqual(request(lambda: None, sample, {}, expected_owners=expected), (200, b""))
                sample.assert_called_once_with()

    def test_running_definition_only_keeps_its_original_request_under_the_live_observer(self):
        request = SMOKE["request_with_action_observation"]
        require_witnesses = SMOKE["require_action_child_witnesses"]
        work = "definition-fixture-work"
        handle = {"ok": True, "status": "running", "operationId": "fallback_" + "x" * 32, "work_id": work}
        for probe, status, body, denied, deadline, late_at, scans, label in (
            (290, 200, handle, False, 102, 2, 2, "tool-running"),
            (290, 200, handle, False, 102, None, 3, "tool-running"),
            (290, 200, handle, False, 100, None, 1, "tool-running"),
            (290, 200, handle, False, None, None, 1, "tool-running"),
            (290, 200, {"ok": True}, False, 102, None, 1, "tool-success"),
            (290, 200, {"ok": False}, True, 102, None, 1, "tool-denied"),
            (290, 200, {**handle, "operationId": "invalid"}, False, 102, None, 1, "unclassified"),
            (290, 200, {**handle, "work_id": "foreign"}, False, 102, None, 1, "tool-running"),
            (290, 200, {key: value for key, value in handle.items() if key != "work_id"},
             False, 102, None, 1, "tool-running"),
            (291, 200, handle, False, 102, None, 1, "tool-success"),
            (290, 401, handle, False, 102, None, 1, "non-ok-http"),
        ):
            response = json.dumps({"jsonrpc": "2.0", "id": probe, "result": {
                "isError": denied, "structuredContent": body,
            }}).encode()
            reply = (status, b"data: " + response + b"\n\n")
            with self.subTest(probe=probe, label=label, deadline=deadline, late_at=late_at):
                pool, future = mock.MagicMock(), mock.Mock()
                pool.__enter__.return_value = pool
                pool.submit.return_value = future
                future.done.return_value = True
                future.result.return_value = reply
                clock, observed, samples = mock.Mock(), {}, []
                elapsed = 100
                clock.monotonic.side_effect = lambda: elapsed

                def sleep(interval):
                    nonlocal elapsed
                    self.assertEqual(interval, 0.0005)
                    elapsed += 1

                clock.sleep.side_effect = sleep

                def observe():
                    samples.append(elapsed)
                    if len(samples) == late_at:
                        observed[(42, 43)] = True

                with mock.patch.dict(request.__globals__, ThreadPoolExecutor=lambda max_workers: pool, time=clock):
                    self.assertEqual(request(lambda: self.fail("Only the submitted request may call send"),
                                             observe, observed, expected_owners=1,
                                             definition_running=(work, deadline) if deadline is not None else None), reply)
                pool.submit.assert_called_once()
                future.result.assert_called_once_with()
                self.assertEqual(len(samples), scans)
                self.assertEqual(clock.sleep.call_count, 2 if scans == 3 else 0)
                if late_at is None:
                    with self.assertRaisesRegex(RuntimeError, f"observed=0, shape=zero, response={label}"):
                        require_witnesses(observed, 1, probe, status=status, response=reply[1])
                else:
                    require_witnesses(observed, 1, probe, status=status, response=reply[1])

    def test_armed_sampler_does_not_send_before_the_rapid_window_is_armed(self):
        from time import sleep

        request = SMOKE["request_with_action_observation"]
        events = []

        def monotonic():
            events.append("armed")
            return 0

        def send():
            self.assertIn("armed", events)
            events.append("actual-send")
            return (200, b"")

        def sample():
            events.append("live-sample")

        with mock.patch.dict(request.__globals__, time=mock.Mock(monotonic=monotonic, sleep=sleep)):
            self.assertEqual(request(send, sample, {}, expected_owners=1), (200, b""))
        self.assertEqual(events[0], "armed")
        self.assertEqual(events.count("actual-send"), 1)
        self.assertEqual(events[-1], "live-sample")

    def test_armed_sampler_bounds_the_burst_and_retains_separate_roles(self):
        request = SMOKE["request_with_action_observation"]
        for expected, initial, diagnostic_units, ready_role, rapid_yields in (
            (0, {}, None, None, 2),
            (1, {}, None, None, 2),
            (1, {}, None, "owner", 0),
            (2, {}, None, "owner", 2),
            (1, {(1, 1): True}, {}, None, 2),
            (1, {(1, 1): True}, {}, "diagnostic", 0),
        ):
            with self.subTest(expected=expected, diagnostic_units=diagnostic_units, role=ready_role):
                pool, future, clock, scheduler = (mock.MagicMock() for _ in range(4))
                pool.__enter__.return_value = pool
                pool.submit.return_value = future
                future.done.side_effect = [False, False, False, True]
                future.result.return_value = (200, b"")
                clock.monotonic.side_effect = [0.0, 0.015, 0.050, 0.110]
                seen = dict(initial)

                def update():
                    if ready_role == "owner":
                        seen[(1, 1)] = True
                    elif ready_role == "diagnostic":
                        diagnostic_units[(2, 2)] = True

                sample = mock.Mock(side_effect=update)
                with mock.patch.dict(request.__globals__, ThreadPoolExecutor=lambda max_workers: pool,
                                     time=clock, os=scheduler):
                    self.assertEqual(request(lambda: None, sample, seen, expected_owners=expected,
                                             diagnostic_units=diagnostic_units), (200, b""))
                self.assertEqual(scheduler.sched_yield.call_count, rapid_yields)
                self.assertEqual(clock.sleep.call_args_list, [mock.call(0.0005)] * (3 - rapid_yields))
                self.assertEqual(sample.call_count, 4)

    def test_live_child_witness_failure_is_bounded_and_keeps_exact_identity_count(self):
        check = SMOKE["require_action_child_witnesses"]
        private = "fixture-identity-never-report"
        pinned = {(private, 1): True}
        check({}, 0, 272)
        check(pinned, 1, 272)
        check({**pinned, (private, 2): True}, 2, 272)
        for observed, expected, count, shape in (
            ({}, 1, "0", "zero"),
            ({(private, 1): False}, 1, "1", "wrong"),
            ({**pinned, (private, 2): True}, 1, "2", "extra"),
            ({**pinned, (private, 2): False, (private, 3): True}, 1, "3+", "extra-with-wrong"),
            (pinned, 2, "1", "missing"),
            (pinned, 0, "1", "extra"),
        ):
            with self.subTest(shape=shape), self.assertRaises(RuntimeError) as error:
                check(observed, expected, 272)
            self.assertEqual(str(error.exception),
                             "Did not observe exactly the expected pinned native Read child for the actual request."
                             f" (probe=272, expected={expected}, observed={count}, shape={shape})")

    def test_child_witness_diagnostic_classifies_only_bounded_reply_shapes(self):
        check = SMOKE["require_action_child_witnesses"]
        private = "never-report-this-response"
        ok = json.dumps({"id": 272, "result": {"isError": False,
                        "structuredContent": {"ok": True, private: private}}}).encode()
        denied = json.dumps({"id": 272, "result": {"isError": True, "content": [private]}}).encode()
        error = json.dumps({"id": 272, "error": {"code": private, "message": private}}).encode()
        for status, body, label in (
            (200, ok, "tool-success"),
            (200, b"event: message\ndata: " + denied + b"\n\n", "tool-denied"),
            (200, error, "rpc-error"),
            (500, error, "non-ok-http"),
            (200, b"data: " + ok + b"\ndata: " + ok + b"\n", "unclassified"),
            (200, ok.replace(b"272", b"273"), "unclassified"),
            (200, ok + b" " * (1024 * 1024), "unclassified"),
        ):
            with self.subTest(label=label), self.assertRaises(RuntimeError) as diagnostic:
                check({}, 1, 272, status=status, response=body)
            self.assertEqual(str(diagnostic.exception),
                             "Did not observe exactly the expected pinned native Read child for the actual request."
                             f" (probe=272, expected=1, observed=0, shape=zero, response={label})")
        with mock.patch.dict(check.__globals__, action_child_reply_shape=mock.Mock(side_effect=AssertionError)):
            check({(7, 9): True}, 1, 272, status=200, response=ok)

    def test_installed_result_requires_its_own_fresh_children(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:result"], [101, 102, 104, 182, 222, 262, 272, 276, 292, 312, 372, 382, 392, 412, 422, 432])
        fail = {"isError": True, "structuredContent": {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE",
                                                       "error": SMOKE["NATIVE_UNAVAILABLE"]}}
        SMOKE["require_withheld_reply"]({"result": fail}, "result")
        for name in ("backgroundOperation", "backgroundOperations", "stdoutOutputRef"):
            with self.assertRaises(RuntimeError):
                SMOKE["require_withheld_reply"]({"result": {**fail, "structuredContent": {
                    **fail["structuredContent"], name: {}}}}, "result")

    def test_installed_history_registers_only_successful_page_probes(self):
        self.assertEqual([k for k, v in self.actions.items() if v == "relai_work:history"], [80, 81, 82])

    def test_installed_text_search_registers_every_shipping_probe(self):
        self.assertEqual([key for key, action in self.actions.items() if action == "relai_search:text"], [50, 51, 52, 53])

    def test_ordered_unique_verified_read_children_and_eof(self):
        for withheld in (True, False):
            rows = [row for row in self.requests if row[0] != 23 or withheld]
            lines = [line for row, line in zip(self.requests, self.lines, strict=True) if row[0] != 23 or withheld]
            frames = SMOKE["private_read_dispatches"](b"private ignored log\n" + b"".join(lines) + self.end)
            self.assertEqual(SMOKE["verify_read_dispatches"](rows, frames, withheld=withheld),
                             [row[0] for row in rows])

    def test_compose_requires_two_distinct_pinned_owners_and_exact_nested_action(self):
        frames = SMOKE["private_read_dispatches"](b"".join(self.lines) + self.end)
        verify = SMOKE["verify_read_dispatches"]
        self.assertEqual(verify(self.requests, frames[:2] + frames[2:4][::-1] + frames[4:], withheld=True),
                         [row[0] for row in self.requests])
        for field, replacement in ((0, 99999), (0, frames[2][0]), (2, frames[2][2]),
                                   (3, "relai_read:default"), (3, "relai_snapshot:default")):
            altered = copy.deepcopy(frames)
            altered[3][field] = replacement
            with self.assertRaises(RuntimeError):
                verify(self.requests, altered, withheld=True)
        with self.assertRaises(RuntimeError):
            verify(self.requests, frames[:3] + frames[4:], withheld=True)

    def test_missing_duplicate_wrong_child_method_and_extra_frame_fail(self):
        frames = SMOKE["private_read_dispatches"](b"".join(self.lines) + self.end)
        bad = ([], frames[1:], frames + frames[:1], frames[::-1])
        for rows in bad:
            with self.assertRaises(RuntimeError):
                SMOKE["verify_read_dispatches"](self.requests, rows, withheld=True)
        for field, replacement in ((0, 99999), (0, frames[0][0]), (1, "resources/read"), (2, frames[0][2])):
            altered = copy.deepcopy(frames)
            altered[1][field] = replacement
            with self.assertRaises(RuntimeError):
                SMOKE["verify_read_dispatches"](self.requests, altered, withheld=True)
        for bad in (b"", self.end[:-1], self.end * 2, self.end + self.lines[0], b"x" + self.lines[0] + self.end,
                    self.lines[0] * 8 + self.end, self.lines[0].replace(b"tools/call", b"tools/list") + self.end,
                    b"RELAI_DEB_READ_DISPATCH=invalid\n" + self.end,
                    b"x" * SMOKE["READ_LOG_LIMIT"] + b"\n" + self.end):
            with self.assertRaises(RuntimeError):
                SMOKE["private_read_dispatches"](bad)

    def test_sanitized_proof_binds_independent_hashes_and_no_private_join_keys(self):
        report = SMOKE["report_installed_read"]
        frames = SMOKE["private_read_dispatches"](b"".join(self.lines) + self.end)
        service_hash = "1" * 64
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict(report.__globals__,
                WITHHELD_OBSERVER_ORIGIN="private-namespace", same_owner_file=mock.Mock()):
            archive = Path(tmp) / "fixture.deb"
            archive.write_bytes(b"inert fixture")
            expected = hashlib.sha256(archive.read_bytes()).hexdigest()
            archive.with_suffix(".deb.sha256").write_text(f"{expected}  {archive.name}\n")
            output = io.StringIO()
            with mock.patch.object(sys, "stdout", output):
                report((self.requests, False, False, None), {"read_frames": frames}, (None, service_hash), archive, "upgrade")
            sanitized = output.getvalue()
            self.assertNotIn("RELAI_INSTALLED_DEB_READ_POSITIVE_SMOKE=", sanitized)
            self.assertNotIn("childPid", sanitized)
            self.assertNotIn("correlation", sanitized)
            self.assertNotIn(frames[0][2], sanitized)
            dispatch = json.loads(sanitized.splitlines()[0].split("=", 1)[1])["productionDispatch"]
            self.assertEqual(dispatch["releaseArtifactSha256"], expected)
            self.assertEqual(dispatch["serviceSha256"], service_hash)
            self.assertFalse(dispatch["usedLegacyFallback"])
            self.assertEqual(dispatch["routedBinding"], "relai_read:default")
            archive.write_bytes(b"changed")
            with self.assertRaises(RuntimeError):
                report((self.requests, False, False, None), {"read_frames": frames}, (None, service_hash), archive, "upgrade")

    def test_first_work_read_requires_exact_distinct_streamed_window(self):
        check = SMOKE["first_work_read_window"]
        text = "const label = 'Café 雪 synthetic';\r\n"
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "read-proof.txt"
            with source.open("wb") as stream:
                for _ in range(17):
                    stream.write(b"x" * (1024 * 1024))
                stream.write(b"\nprevious line\n" + text.encode())
            size, returned = source.stat().st_size, len(text.encode())
            sha = SMOKE["digest"](source)
            item = {"type": "file", "path": source.name, "content": text, "bytes": size, "returnedBytes": returned,
                    "sha256": sha, "lineCount": 4, "lineRange": {"startLine": 3, "endLine": 3, "totalLines": 4},
                    "truncated": False}
            value = {"ok": True, "workspace": SMOKE["PROJECT_ALIAS"], "requestedCount": 1, "returnedCount": 1,
                     "items": [item]}
            self.assertEqual(check(value, source, sha, text), (size, returned))
            self.assertEqual(check({**value, "skipped": []}, source, sha, text), (size, returned))
            for key, bad in (("content", "previous line\n"), ("content", text.replace("\r", "")),
                             ("bytes", returned), ("returnedBytes", len(text)), ("sha256", "0" * 64),
                             ("lineRange", {"startLine": 2, "endLine": 2, "totalLines": 4}),
                             ("lineCount", 3), ("truncated", True), ("path", "other.txt")):
                with self.subTest(key=key), self.assertRaises(RuntimeError):
                    check({**value, "items": [{**item, key: bad}]}, source, sha, text)
            for bad in ({"workspace": "other"}, {"skipped": ["unexpected"]}, {"skipped": None}, {"returnedCount": True}):
                with self.assertRaises(RuntimeError):
                    check({**value, **bad}, source, sha, text)
            with source.open("r+b") as changed:
                changed.write(b"y")
            with self.assertRaises(RuntimeError):
                check(value, source, sha, text)

    def test_first_work_smoke_bound_to_push_lifecycle_and_restored_owner(self):
        report = SMOKE["report_installed_read"]
        actions = {k: self.actions[k] for k in (17, 140, 30, 31, 33)}
        frames = SMOKE["private_read_dispatches"](b"".join(self.lines) + self.end)
        rows = list(self.requests)
        for key, before in ((17, 23), (140, 23), (30, 32), (31, 32), (33, None)):
            at = [row[0] for row in rows].index(before) if before is not None else len(rows)
            rows.insert(at, (key, "tools/call", 50000 + key))
            # The nested Compose Read before these probes contributes a second private frame.
            frames.insert(at + 1, [50000 + key, "tools/call", str(uuid.uuid4()), actions[key]])
        receipt = {"read_frames": frames, "code": 0, "rust_bootstraps": 0}
        window = (17 * 1024 * 1024 + 123, 53, 1)
        candidate = "a" * 40
        env = {"GITHUB_SHA": candidate, "GITHUB_RUN_ID": "12345", "GITHUB_RUN_ATTEMPT": "1"}
        marker = "RELAI_INSTALLED_DEB_READ_POSITIVE_SMOKE="
        guard = mock.Mock()
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict(report.__globals__,
                RELEASE_INPUT=True, WITHHELD_OBSERVER_ORIGIN="private-namespace", same_owner_file=mock.Mock(),
                ADDITIONAL_ACTION_PROBES=actions, proof_ci_guard=guard), mock.patch.dict(os.environ, env), \
                mock.patch.object(subprocess, "check_output", return_value=candidate.encode() + b"\n"):
            archive = Path(tmp) / "fixture.deb"
            archive.write_bytes(b"fixture")
            digest = SMOKE["digest"](archive)
            archive.with_suffix(".deb.sha256").write_text(f"{digest}  {archive.name}\n")
            def emit(lifecycle, measured=window):
                output = io.StringIO()
                with mock.patch.object(sys, "stdout", output):
                    report((rows, False, False, measured), receipt, (None, "1" * 64), archive, lifecycle)
                return output.getvalue()
            for lifecycle in ("fresh", "upgrade"):
                output = emit(lifecycle)
                self.assertNotIn(frames[-1][2], output)
                self.assertNotIn("private-namespace", output)
                [smoke] = [json.loads(line[len(marker):]) for line in output.splitlines() if line.startswith(marker)]
                self.assertEqual((smoke["candidateCommit"], smoke["runId"], smoke["lifecycle"]),
                                 (candidate, "12345", lifecycle))
                self.assertEqual(smoke["readProbe"], 32)
                self.assertEqual(smoke["kind"], "positive-production-shaped-smoke")
                self.assertEqual(smoke["productionDispatch"]["releaseArtifactSha256"], digest)
                self.assertEqual(smoke["productionDispatch"]["serviceSha256"], "1" * 64)
                self.assertIs(smoke["productionDispatch"]["usedLegacyFallback"], False)
            self.assertEqual(guard.call_count, 2)
            with mock.patch.dict(report.__globals__, WITHHELD_OBSERVER_ORIGIN=None):
                unmasked_rows = [row for row in rows if row[0] not in (17, 140, 23)]
                unmasked_frames = [f for f in frames if f[0] not in (50017, 50140, 50023)]
                output = io.StringIO()
                with mock.patch.object(sys, "stdout", output):
                    report((unmasked_rows, False, False, window), {**receipt, "read_frames": unmasked_frames},
                           (None, "1" * 64), archive, "fresh")
                self.assertNotIn(marker, output.getvalue())
            for name, bad in (("GITHUB_SHA", "b" * 40), ("GITHUB_RUN_ID", "12X"), ("GITHUB_RUN_ATTEMPT", "0")):
                with mock.patch.dict(os.environ, {name: bad}), self.assertRaises(RuntimeError):
                    emit("fresh")
            with self.assertRaises(RuntimeError):
                emit("fresh", (*window[:2], 2))
            with self.assertRaises(RuntimeError):
                emit("pristine")
            with mock.patch.dict(receipt, code=1), self.assertRaises(RuntimeError):
                emit("upgrade")
            frames[-2][0] += 1
            with self.assertRaises(RuntimeError):
                emit("fresh")


class RetainedDebRead(unittest.TestCase):
    def test_only_a_real_producer_receipt_and_exact_scoped_cursor_pass(self):
        alias, work, ref = SMOKE["PROJECT_ALIAS"], "fixture-work", "spill_" + "A" * 24
        fixture = bytes(range(256)) * 12
        expected = fixture[1000:2000]
        producer = {"ok": True, "workspace": alias, "executed": True, "commandSucceeded": True, "exitCode": 0,
                    "stdoutBytes": len(fixture), "stdoutTruncated": True, "stdoutOutputRef": ref}
        item = {"type": "output", "outputRef": ref, "bytes": len(fixture), "byteOffset": 1000,
                "returnedBytes": 1000, "nextOffset": 2000, "truncated": True, "encoding": "utf8", "invalidUtf8": True,
                "content": expected.decode("utf-8", errors="replace"), "base64": base64.b64encode(expected).decode("ascii")}
        def tool(name, arguments):
            return {"name": name, "arguments": {"workspace": alias, **arguments}}
        def exercise(produced, returned, workspace=alias):
            call = mock.Mock(side_effect=[{"structuredContent": produced}, {"structuredContent": {
                "ok": True, "workspace": workspace, "requestedCount": 1, "returnedCount": 1, "items": [returned]}}])
            try:
                SMOKE["prove_retained_deb_read"](call, tool, work, fixture)
            finally:
                self.assertEqual(call.call_args_list[0], mock.call(26, "tools/call", tool("relai_exec", {
                    "work_id": work, "executable": "/usr/bin/cat", "argv": ["read-proof.bin"], "maxOutputBytes": 1000}), canonical=True))
                if call.call_count > 1:
                    self.assertEqual(call.call_args_list[1:], [mock.call(27, "tools/call", tool("relai_read", {
                        "work_id": work, "outputRef": ref, "byteOffset": 1000, "maxBytes": 1000}), canonical=True)])
            return call.call_count
        self.assertEqual(exercise(producer, item), 2)
        for field, wrong in (("stdoutOutputRef", "not-a-spill"), ("stdoutTruncated", False), ("commandSucceeded", False)):
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                exercise({**producer, field: wrong}, item)
        for field, wrong in (("outputRef", ref + "Z"), ("byteOffset", 0), ("nextOffset", 1999), ("truncated", False),
                             ("base64", base64.b64encode(fixture[:1000]).decode("ascii")), ("content", "wrong")):
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                exercise(producer, {**item, field: wrong})
        with self.assertRaises(RuntimeError):
            exercise(producer, item, workspace="another-project")


    def test_running_exec_reuses_the_scoped_result_once_and_binds_the_cursor_to_the_sole_receipt(self):
        alias, work, ref = SMOKE["PROJECT_ALIAS"], "fixture-work", "spill_" + "B" * 24
        op, other = "fallback_" + str(uuid.uuid4()), "fallback_" + str(uuid.uuid4())
        fixture = bytes(range(256)) * 12
        body = {"ok": True, "workspace": alias, "executed": True, "commandSucceeded": True, "exitCode": 0,
                "stdoutBytes": len(fixture), "stdoutTruncated": True, "stdoutOutputRef": ref}
        pending = {"ok": True, "workspace": alias, "work_id": work, "status": "running", "operationId": op}
        summary = {"workspace": alias, "work_id": work, "status": "completed", "tool": "relai_exec",
                   "operationId": op, "resultSummary": {"stdoutOutputRef": ref}}
        row = {**summary, "resultAvailable": True, "resultSource": "live", "resultTruncated": False, "result": body}
        result = {"ok": True, "workspace": {"alias": alias}, "work_id": work, "operationId": op, "backgroundOperation": row}
        cursor = {"type": "output", "outputRef": ref, "bytes": len(fixture), "byteOffset": 1000, "returnedBytes": 1000,
                  "nextOffset": 2000, "truncated": True, "encoding": "utf8", "invalidUtf8": True,
                  "content": fixture[1000:2000].decode("utf-8", errors="replace"),
                  "base64": base64.b64encode(fixture[1000:2000]).decode("ascii")}

        def tool(name, args):
            return {"name": name, "arguments": {"workspace": alias, **args}}

        def exercise(issued=pending, retrieved=result, items=(summary,), returned=cursor):
            replies = {26: issued, 101: retrieved, 102: result,
                       27: {"ok": True, "workspace": alias, "requestedCount": 1, "returnedCount": 1, "items": [returned]},
                       100: {"ok": True, "backgroundOperations": items}, 103: {"ok": True, "backgroundOperations": [summary]}}
            call = mock.Mock(side_effect=lambda n, *a, **kw: {"structuredContent": replies[n]})
            try:
                reference, handle = SMOKE["prove_retained_deb_read"](call, tool, work, fixture)
                identity = SMOKE["deb_result_operation"](call, tool, work, reference, 100, pending_operation=handle)
                SMOKE["prove_selected_deb_result"](call, tool, work, reference, identity, len(fixture),
                                                   pending_exec=handle is not None)
            finally:
                ids = [entry.args[0] for entry in call.call_args_list]
                self.assertEqual(ids.count(26), 1)
                self.assertLessEqual(ids.count(101), 1)
            self.assertEqual((reference, identity), (ref, op))
            self.assertIn(mock.call(101, "tools/call", tool("relai_work", {
                "action": "result", "operationId": op, "work_id": work,
                "waitMs": 5000 if handle else 0, "maxResponseBytes": 65536}), canonical=True), call.call_args_list)
            return ids

        self.assertEqual(exercise(), [26, 101, 27, 100, 102, 103])
        self.assertEqual(exercise(issued=body), [26, 27, 100, 101, 102, 103])
        for bad in ({"ok": False}, {"operationId": "not-an-operation"}, {"workspace": "other"}, {"work_id": "other"},
                    {"executed": True}, {"stdoutOutputRef": ref}, {"status": "completed"}):
            with self.subTest(issued=bad), self.assertRaises(RuntimeError):
                exercise(issued={**pending, **bad})
        for bad in ({"operationId": other}, {"tool": "relai_inspect"}, {"work_id": "other"}, {"workspace": "other"},
                    {"resultAvailable": False}, {"resultSource": "other"}, {"status": "running"}, {"resultTruncated": True},
                    {"result": {**body, "stdoutBytes": len(fixture) - 1}}, {"result": {**body, "exitCode": False}},
                    {"result": {**body, "stdoutOutputRef": ref + "z"}}, {"noticeScope": "private"}):
            with self.subTest(row=bad), self.assertRaises(RuntimeError):
                exercise(retrieved={**result, "backgroundOperation": {**row, **bad}})
        for items in ([], [{**summary, "operationId": other}], [summary, summary],
                      [summary, {**summary, "operationId": other, "resultSummary": {}}]):
            with self.subTest(items=items), self.assertRaises(RuntimeError):
                exercise(items=items)
        with self.assertRaises(RuntimeError):
            exercise(returned={**cursor, "base64": "wrong"})


class WithheldObserverTests(unittest.TestCase):
    def test_draft_diff_retirement_is_exact_for_the_sealed_debian_package(self):
        replacements = PACKAGE["draft_pr_release_modules"]()
        path = "src/repo/draftDiffOwner.js"
        source = (ROOT / path).read_bytes()
        self.assertIn(b"runReadOnlyProcess", source)
        self.assertEqual(replacements[path],
                         b"export { executeDraftDiffUnit as runDraftDiffObservation, executeDraftRefUnit as runDraftRefObservation } from '../mcp/installedExec.js';\n")
        with tempfile.TemporaryDirectory() as temp:
            p = Path(temp)
            resources = p / "resources"
            declared = []
            for relative in replacements:
                body = (ROOT / relative).read_bytes()
                target = resources / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(body)
                declared.append({"path": relative, "bytes": len(body),
                                 "sha256": hashlib.sha256(body).hexdigest(), "executable": False})
            inventory = resources / "relai-service-runtime.json"
            inventory.write_text(json.dumps({"schemaVersion": 1, "packageIdentity": "com.relai.mcp",
                                             "platform": "linux", "arch": "x64", "files": declared}))
            binary = p / "relai-mcp"
            binary.write_bytes(b"inert canonical binary fixture")
            receipt = PACKAGE["canonical_action_receipt"](p, binary)
            PACKAGE["apply_release_action_modules"](resources, PACKAGE["release_contract"]()["resource_root"],
                                                   binary, receipt, replacements)
            PACKAGE["verify_released_draft_pr_payload"](resources)
            self.assertEqual((resources / path).read_bytes(), replacements[path])
            rows = json.loads(inventory.read_bytes())["files"]
            self.assertIn({"path": path, "bytes": len(replacements[path]),
                           "sha256": hashlib.sha256(replacements[path]).hexdigest(), "executable": False}, rows)
            (resources / path).write_bytes(source)
            with self.assertRaises(SystemExit):
                PACKAGE["verify_released_draft_pr_payload"](resources)
        self.assertEqual((ROOT / path).read_bytes(), source)

    def test_non_git_fixture_requires_rust_worktree_refusal_without_output(self):
        verify = SMOKE["require_git_worktree_denial"]
        error = f"Workspace '{SMOKE['PROJECT_ALIAS']}' is not a git work tree."
        value = {"ok": False, "error": error}
        def reply(body, flag=True):
            return {"result": {"isError": flag, "structuredContent": body}}
        verify(reply(value))
        for changed in ({"error": "Legacy Git repository admission was removed."},
                        {"errorCode": "LEGACY_GIT_ADMISSION_REMOVED"}, {"diff": ""}, {"changedFiles": []}):
            with self.assertRaisesRegex(RuntimeError, "selected Rust worktree check|installed Rust worktree check"):
                verify(reply({**value, **changed}))
        with self.assertRaises(RuntimeError):
            verify(reply(value, False))
        with tempfile.TemporaryDirectory() as scratch:
            project = Path(scratch)
            call = mock.Mock()
            tool = lambda name, args: {"name": name, "arguments": {"workspace": SMOKE["PROJECT_ALIAS"], **args}}
            SMOKE["prove_deb_git_worktree_denials"](call, tool, project, "fixture")
            self.assertEqual([item.args[:2] for item in call.call_args_list],
                             [(332, "tools/call"), (482, "tools/call")])
            (project / ".git").mkdir()
            call.reset_mock()
            with self.assertRaises(RuntimeError):
                SMOKE["prove_deb_git_worktree_denials"](call, tool, project, "fixture")
            call.assert_not_called()

    def test_no_draft_probe_accepts_a_direct_node_git_observation(self):
        probes = SMOKE["FIXED_GIT_PROBES"]
        limits = SMOKE["FIXED_GIT_OBSERVATION_PROBES"]
        self.assertTrue({330, 331, 332, 338, 339, 482} <= probes)
        self.assertEqual(limits, {480, 481})

    # These are guard/shape tests. No sudo, unshare, nsenter, mount, service
    # launcher, or mutation of the installed filesystem is executed here.
    root_row = b"21 1 8:1 / / rw - ext4 /dev/root rw\n"
    mask_row = b"22 21 8:1 /mask /usr/libexec/rel-ai-mcp-launcher/relai-mcp rw - ext4 /dev/root rw\n"

    def test_mount_table_only_accepts_private_expected_state(self):
        check = SMOKE["private_mount_table"]
        check(self.root_row)
        check(self.root_row + self.mask_row, masked=True)
        for payload, masked in [(self.mask_row, False), (self.root_row, True),
                                (self.root_row + 2 * self.mask_row, True),
                                (b"truncated", False), (b"x" * (4 * 1024 * 1024 + 1), False)]:
            with self.assertRaises(RuntimeError):
                check(payload, masked=masked)
        for flag in (b"shared:3", b"master:9", b"propagate_from:10"):
            with self.assertRaises(RuntimeError):
                check(self.root_row.replace(b"rw -", b"rw " + flag + b" -"))

    def test_only_explicit_github_hosted_push_can_enter(self):
        guard = SMOKE["proof_ci_guard"]
        repo, ref = "Kyne0328/rel-ai-chatgpt-web-harness", "refs/heads/rust-port"
        env = {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted", "DISPLAY": ":99",
               "DBUS_SESSION_BUS_ADDRESS": "unix:path=/stub", "GSETTINGS_BACKEND": "memory",
               "GITHUB_REPOSITORY": repo, "GITHUB_REF": ref, "GITHUB_EVENT_NAME": "push",
               "GITHUB_WORKFLOW_REF": f"{repo}/.github/workflows/rust-native-desktop-package.yml@{ref}"}
        with mock.patch.dict(os.environ, env, clear=True), mock.patch.object(os, "geteuid", return_value=1001):
            guard()
            for key in env:
                with mock.patch.dict(os.environ, {key: ""}), self.assertRaises(RuntimeError):
                    guard()
        body = SMOKE["withheld_deb_owner"]
        command = mock.Mock(side_effect=AssertionError("unexpected command"))
        for release, origin in ((False, "123"), (True, None)):
            with mock.patch.dict(body.__wrapped__.__globals__, RELEASE_INPUT=release, WITHHELD_OBSERVER_ORIGIN=origin,
                                 observer_mount_command=command), self.assertRaises(RuntimeError):
                with body(2, (None, "hash")):
                    self.fail("unselected observer entered")
        command.assert_not_called()

    def test_namespace_guard_rejects_sibling_stale_or_other_app(self):
        guard = SMOKE["verify_withheld_observer"]
        origin = "123:7:12:34:1001:1001"
        namespaces = {123: (12, 34), "self": (12, 35), 125: (12, 35)}
        def lookup(pid="self"):
            return namespaces[pid]
        ancestry = mock.Mock()
        with mock.patch.dict(guard.__globals__, proof_ci_guard=lambda: None, require_observer_ancestry=ancestry,
                             observer_namespace=lookup, observer_mount_table=lambda: self.root_row,
                             process_identity=lambda _pid: (1, 7)), \
             mock.patch.multiple(os, getuid=lambda: 1001, geteuid=lambda: 1001,
                                 getgid=lambda: 1001, getegid=lambda: 1001):
            self.assertEqual(guard(origin, [125]), Path("/proc/123/root/usr/libexec/rel-ai-mcp-launcher/relai-mcp"))
            for invalid in (origin.replace(":7:", ":6:"), origin.replace(":34:", ":36:"),
                            origin.replace("1001", "0"), "arbitrary"):
                with self.assertRaises(RuntimeError):
                    guard(invalid, [125])
            for key, value in (("self", (12, 34)), (125, (12, 36))):
                with mock.patch.dict(namespaces, {key: value}), self.assertRaises(RuntimeError):
                    guard(origin, [125])
            ancestry.side_effect = RuntimeError("outside PID is not our supervisor")
            with self.assertRaises(RuntimeError):
                guard(origin, [125])

    def test_command_is_namespace_scoped_with_fixed_target(self):
        command = SMOKE["observer_mount_command"]
        target = str(SMOKE["CANONICAL_RELEASE_OWNER"])
        with mock.patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0)) as run:
            command(Path("/inert/fixture"))
            command()
            prefix = ["/usr/bin/sudo", "-n", "--", "/usr/bin/nsenter", f"--mount=/proc/{os.getpid()}/ns/mnt", "--"]
            self.assertEqual([c.args[0] for c in run.call_args_list], [
                prefix + ["/usr/bin/mount", "--bind", "--", "/inert/fixture", target],
                prefix + ["/usr/bin/umount", "--", target],
            ])

    def test_outside_witness_requires_ancestral_root_unshare_not_a_sibling(self):
        ancestry = SMOKE["require_observer_ancestry"]
        with tempfile.TemporaryDirectory(prefix="relai-mock-proc-") as tmp:
            proc = Path(tmp)
            for pid, arguments, owner in [(7, b"/usr/bin/unshare\x00--mount\x00--propagation\x00private\x00--fork\x00", 0),
                                         (9, b"/usr/bin/python3\x00-I\x00fixture\x00", 1001)]:
                process = proc / str(pid)
                process.mkdir()
                (process / "cmdline").write_bytes(arguments)
                (process / "status").write_text(f"Name:\ttest\nUid:\t{owner}\t{owner}\t{owner}\t{owner}\n")
            with mock.patch.dict(ancestry.__globals__, Path=lambda value: proc if value == "/proc" else Path(value),
                                 process_identity=lambda pid: ({9: 7, 7: 3, 3: 1}[pid], 10)), \
                 mock.patch.object(os, "getppid", return_value=9):
                ancestry(3)
                # The trace may read the mock outside PID while walking past
                # it to look for the nonexistent wrong parent.
                (proc / "3").mkdir()
                (proc / "3/cmdline").write_bytes(b"outside\0")
                with self.assertRaises(RuntimeError):
                    ancestry(12)
                with self.assertRaises(RuntimeError):
                    ancestry(9)
                (proc / "7/status").write_text("Uid:\t1001\t1001\t1001\t1001\n")
                with self.assertRaises(RuntimeError):
                    ancestry(3)
                (proc / "7/status").write_text("Uid:\t0\t0\t0\t0\n")
                (proc / "7/cmdline").write_bytes(b"/usr/bin/unshare\0--net\0")
                with self.assertRaises(RuntimeError):
                    ancestry(3)

    def test_inert_mask_is_exact_non_executable_and_not_a_replaced_file(self):
        check = SMOKE["require_masked_owner"]
        with tempfile.TemporaryDirectory(prefix="relai-mock-owner-") as tmp:
            inert, other = Path(tmp) / "inert", Path(tmp) / "other"
            inert.touch(mode=0o000)
            other.touch(mode=0o000)
            with mock.patch.dict(check.__globals__, CANONICAL_RELEASE_OWNER=inert):
                pin = inert.lstat()
                check(pin)
                with self.assertRaises(RuntimeError):
                    check(other.lstat())
                inert.chmod(0o700)
                with self.assertRaises(RuntimeError):
                    check(pin)

    def test_private_mask_restores_on_request_error_or_ambiguous_timeout(self):
        body = SMOKE["withheld_deb_owner"]
        for case in ("success", "request-error", "timed-out-after-mount", "restore-fails"):
            with self.subTest(case=case):
                state = {"mask": False}
                commands = []
                def command(mask=None):
                    commands.append("bind" if mask else "restore")
                    if mask is None and case == "restore-fails":
                        raise RuntimeError("cannot restore the exact owner")
                    state["mask"] = mask is not None
                    if mask is not None:
                        self.assertEqual(mask.stat().st_mode & 0o777, 0)
                        if case == "timed-out-after-mount":
                            raise subprocess.TimeoutExpired("mock-only", 5)
                def verify(_origin, _pids=(), *, masked=False):
                    self.assertEqual(masked, state["mask"])
                    return Path("/outside-fixed-owner")
                def run():
                    with body(13, (object(), "sha")):
                        self.assertTrue(state["mask"])
                        if case == "request-error":
                            raise ValueError("refusal assertion did not pass")
                inert_pin = mock.Mock()
                with mock.patch.dict(body.__wrapped__.__globals__, RELEASE_INPUT=True, WITHHELD_OBSERVER_ORIGIN="fixture",
                                     process_identity=lambda pid: (pid - 1, 10), verify_withheld_observer=verify,
                                     require_masked_owner=inert_pin, same_owner_file=mock.Mock(),
                                     observer_mount_command=command,
                                     observer_mount_table=lambda: self.root_row + (self.mask_row if state["mask"] else b"")):
                    if case == "success":
                        run()
                    else:
                        error = {"request-error": ValueError, "timed-out-after-mount": subprocess.TimeoutExpired,
                                 "restore-fails": RuntimeError}[case]
                        with self.assertRaises(error):
                            run()
                self.assertEqual(commands, ["bind", "restore"])
                self.assertEqual(state["mask"], case == "restore-fails")
                self.assertGreaterEqual(inert_pin.call_count, 1)

    def test_withheld_computer_displays_and_unapproved_batch_admit_no_metadata(self):
        check = SMOKE["require_withheld_reply"]
        for kind, probe, code in (
            ("computer-displays", 664, "NATIVE_ACTION_UNAVAILABLE"),
            ("computer-batch", 665, "NATIVE_ACTION_UNAVAILABLE"),
            ("computer-displays-unapproved", 663, "COMPUTER_APP_APPROVAL_REQUIRED"),
        ):
            body = {"ok": False, "errorCode": code, "error": SMOKE["NATIVE_UNAVAILABLE"]}
            check({"result": {"isError": True, "structuredContent": body}}, kind, probe_id=probe)
            for bad in ({"ok": True}, {"errorCode": "NATIVE_COMPUTER_DISPLAYS_UNAVAILABLE"},
                        *({key: None} for key in ("displays", "results", "image", "count", "engine"))):
                with self.subTest(kind=kind, bad=bad), self.assertRaises(RuntimeError):
                    check({"result": {"isError": True, "structuredContent": {**body, **bad}}}, kind, probe_id=probe)

    def test_withheld_push_requires_the_exact_no_effect_error(self):
        check = SMOKE["require_withheld_reply"]
        body = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        denied = {"result": {"isError": True, "structuredContent": body}}
        check(denied, "push", probe_id=497)
        for bad in ({"ok": True}, {"errorCode": "PUBLISH_PUSH_OUTCOME_UNKNOWN"}, {"push": {}},
                    {"remote": "origin"}, {"branch": "main"}, {"setUpstream": False}, {"mutationEffect": "unknown"}):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                check({"result": {"isError": True, "structuredContent": {**body, **bad}}}, "push", probe_id=497)

    def test_withheld_envelope_diagnostics_do_not_expose_reply(self):
        check = SMOKE["require_withheld_reply"]
        private = "must-not-appear-in-ci"
        unavailable = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        valid = {"isError": True, "structuredContent": unavailable,
                 "content": [{"type": "text", "text": SMOKE["NATIVE_UNAVAILABLE"]}]}
        check({"result": valid}, "read", probe_id=18)
        check({"error": {"message": SMOKE["NATIVE_UNAVAILABLE"]}}, "resource", probe_id=21)
        for reply, shape in (
            ({"error": {"code": private, "message": private}}, "rpc-error"),
            ({"result": private}, "malformed-tool-envelope"),
            ({"result": {"isError": False, "structuredContent": {"ok": True, private: private}}}, "tool-success"),
            ({"result": {"structuredContent": {"ok": False}}}, "missing-tool-error"),
            ({"result": {"isError": True, "structuredContent": {private: private}}}, "missing-denied-body"),
            ({"result": {**valid, "content": [{"type": private, "uri": private}]}}, "non-text-content"),
        ):
            with self.subTest(shape=shape), self.assertRaises(RuntimeError) as error:
                check(reply, "read", probe_id=18)
            self.assertEqual(str(error.exception),
                             f"Unexpected withheld tool response. (probe=18, kind=read, shape={shape})")
        with self.assertRaises(RuntimeError) as error:
            check({"result": {private: private}}, "resource", probe_id=21)
        self.assertEqual(str(error.exception),
                         "Withheld artifact redemption did not fail at the canonical owner."
                         " (probe=21, kind=resource, shape=resource-result)")

    def test_real_nested_contract_and_stable_work_fields(self):
        refusal = SMOKE["require_withheld_reply"]
        unavailable = {"ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE", "error": SMOKE["NATIVE_UNAVAILABLE"]}
        def tool(value):
            return {"result": {"isError": True, "structuredContent": value,
                               "content": [{"type": "text", "text": "refused"}]}}
        refusal(tool(unavailable), "read")
        refusal(tool(unavailable), "goal-status")
        for key in ("goalActive", "modeAcknowledgement", "chatLink", "historyRevision"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: "fixture"}), "goal-status")
        refusal(tool(unavailable), "snapshot")
        for extra in ({"files": []}, {"manifestContents": {}}, {"skills": []},
                      {"errorCode": "LEGACY_SNAPSHOT_OWNER_REMOVED"}):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, **extra}), "snapshot")
        leaked = tool(unavailable)
        leaked["result"]["content"][0]["text"] = "read-proof.txt"
        with self.assertRaises(RuntimeError):
            refusal(leaked, "snapshot")
        refusal(tool(unavailable), "checkpoint")
        for key in ("checkpointId", "createdAt", "checkpointJson", "payloadSha256", "diff", "reviewedFiles", "replayed"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: "fixture"}), "checkpoint")
        refusal(tool(unavailable), "replay")
        for key in ("diff", "replayed", "reviewedFiles", "payloadSha256", "replayJson"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: "fixture"}), "replay")
        refusal(tool(unavailable), "browser-status")
        for key in ("activeSessionCount", "sessions", "sessionId", "tabs", "profile", "handoff", "slot", "ordinal"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: False}), "browser-status")
        with self.assertRaises(RuntimeError):
            refusal(tool({**unavailable, "note": "chromium"}), "browser-status")
        refusal(tool(unavailable), "computer-status")
        code = unavailable["errorCode"]
        timing = {"executed": True, "deadlineKind": "admission", "terminationCertainty": "unknown"}
        timeline = {"phase": "running", "errorCode": code, **timing}
        details = {"code": code, "operation": "write", "source": "rel-ai-mcp", "retryable": False,
                   "requiresUserConfirmation": False, "allowedAlternatives": [], "timeline": timeline, **timing}
        stopped = {**unavailable, **timing, "retryable": False, "timeline": timeline, "errorDetails": details}
        for probe, kind in ((534, "computer-approve-app"), (535, "computer-revoke-app")):
            refusal(tool(stopped), kind)
            work = "12345678-abcd-4000-8123-abcdefabcdef"
            exact = {**stopped, "errorDetails": {**details, "taskId": work}}
            refusal(tool(exact), kind, probe_id=probe, expected_work_id=work)
            for rejected, expected in (
                (stopped, work),
                (exact, None),
                ({**exact, "errorDetails": {**details, "taskId": "fedcba98-abcd-4000-8123-abcdefabcdef"}}, work),
                ({**exact, "errorDetails": {**details, "taskId": work, "approvedApps": []}}, work),
                ({**exact, "taskId": work}, work),
            ):
                with self.assertRaisesRegex(RuntimeError, "computer-scope-mismatch"):
                    refusal(tool(rejected), kind, probe_id=probe, expected_work_id=expected)
            with self.assertRaises(RuntimeError):
                refusal(tool(exact), kind, probe_id=531, expected_work_id=work)
            for key in ("approved", "app", "approvedApps", "warning", "tier", "change",
                        "evict", "member", "configured", "approvedCount", "slot", "ordinal"):
                with self.assertRaises(RuntimeError):
                    refusal(tool({**stopped, key: False}), kind)
            for malformed in (unavailable, {**stopped, "timeline": {**timeline, "phase": "spawned"}},
                              {**stopped, "errorDetails": {**details, "approved": True}}, {**stopped, "retryable": True}):
                with self.assertRaises(RuntimeError):
                    refusal(tool(malformed), kind)
        refusal(tool(stopped), "computer-stop")
        for key in ("executed", "released", "controlling", "lockedBy", "approvedApps", "cancel", "clear", "slot", "ordinal"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**stopped, key: False}), "computer-stop")
        for malformed in (unavailable, {**stopped, "timeline": {**timeline, "phase": "spawned"}},
                          {**stopped, "errorDetails": {**details, "released": True}}, {**stopped, "retryable": True}):
            with self.assertRaises(RuntimeError):
                refusal(tool(malformed), "computer-stop")
        for key in ("enabled", "available", "platform", "engine", "displays", "approvedApps",
                    "controlling", "lockedBy", "lockSince", "banner"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: False}), "computer-status")
        with self.assertRaises(RuntimeError):
            refusal(tool({**unavailable, "note": "@midscene/computer"}), "computer-status")
        refusal(tool(unavailable), "inspect")
        for key in ("diagnosticCommands", "diagnostics", "diagnosticsExecuted", "validationCommands",
                    "languageServers", "languages", "facts", "index"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: []}), "inspect")
        with self.assertRaises(RuntimeError):
            refusal(tool({**unavailable, "note": "make:Doctor"}), "inspect")
        refusal(tool(unavailable), "http")
        for key in ("responseBytes", "reachable", "statusCode", "finalUrl", "title"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: "fixture"}), "http")
        refusal(tool(unavailable), "checks")
        for key in ("checks", "commands", "results", "validationStatus"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: []}), "checks")
        refusal(tool(unavailable), "diagnostics")
        for key in ("diagnostics", "results", "commands", "diagnosticCount"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: []}), "diagnostics")
        with self.assertRaises(RuntimeError):
            refusal(tool({**unavailable, "note": "InstalledDiagnosticFixture"}), "diagnostics")
        refusal(tool(unavailable), "search")
        for key in ("matches", "results", "files", "queries", "matchCount"):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, key: []}), "search")
        with self.assertRaises(RuntimeError):
            refusal(tool({**unavailable, "note": "InstalledSearchFixture chapter 14"}), "search")
        exec_denied = {"ok": False, "errorCode": "NATIVE_ACTION_OWNER_UNAVAILABLE", "executed": False,
                       "retryable": False}
        refusal(tool(exec_denied), "exec")
        for extra in ({"executed": True}, {"retryable": True}, {"stdout": "unexpected"}, {"stdoutOutputRef": "unexpected"},
                      {"errorCode": "NATIVE_ACTION_UNAVAILABLE"}):
            with self.assertRaises(RuntimeError):
                refusal(tool({**exec_denied, **extra}), "exec")
        refusal({"error": {"message": SMOKE["NATIVE_UNAVAILABLE"]}}, "resource")
        for extra in ({"ok": True}, {"items": []}, {"resourceLink": {}}, {"errorCode": "LEGACY_READ_OWNER_REMOVED"}):
            with self.assertRaises(RuntimeError):
                refusal(tool({**unavailable, **extra}), "read")
        with self.assertRaises(RuntimeError):
            refusal({"result": {"contents": []}, "error": {"message": SMOKE["NATIVE_UNAVAILABLE"]}}, "resource")
        nested = {"ok": False, "errorCode": "COMPOSITION_CHILD_FAILED", "calls": [
            {"tool": "relai_read", "status": "failed", "ok": False, "errorCode": "NATIVE_ACTION_UNAVAILABLE"}],
            "outputs": [{"type": "text", "text": json.dumps(unavailable)}]}
        refusal(tool(unavailable), "compose")
        for incorrect in (nested, {**unavailable, "calls": []}, {**unavailable, "outputs": []},
                          {**unavailable, "compositionId": "stale"}, {**unavailable, "compositionOutputRef": "stale"}):
            with self.assertRaises(RuntimeError):
                refusal(tool(incorrect), "compose")
        with self.assertRaises(RuntimeError):
            refusal(tool({**nested, "outputs": []}), "compose")
        with self.assertRaises(RuntimeError):
            refusal(tool({**nested, "outputs": [{"type": "text", "text": '{"ok":true}'}]}), "compose")
        capture = SMOKE["compact_work_proof"]
        plan = {"revision": 1, "steps": [{"id": "read", "status": "in_progress"}]}
        value = {"ok": True, "work_id": "synthetic", "workspace": {"alias": SMOKE["PROJECT_ALIAS"]},
                 "task": {"plan": plan, "status": "planning"}}
        self.assertEqual(capture({"structuredContent": value}, "synthetic"), ("synthetic", "planning", plan))
        projectless = {key: item for key, item in value.items() if key != "workspace"}
        self.assertEqual(capture({"structuredContent": projectless}, "synthetic", expected_workspace=None),
                         ("synthetic", "planning", plan))
        with self.assertRaises(RuntimeError):
            capture({"structuredContent": value}, "synthetic", expected_workspace=None)
        with self.assertRaises(RuntimeError):
            capture({"structuredContent": projectless}, "synthetic")
        for change in ({"task": {}}, {"task": {"plan": {}, "status": "planning"}},
                       {"work_id": "other"}, {"workspace": {"alias": "other"}},
                       {"workspace": SMOKE["PROJECT_ALIAS"]}, {"workspace": None}, {"ok": False}):
            with self.assertRaises(RuntimeError):
                capture({"structuredContent": {**value, **change}}, "synthetic")


if __name__ == "__main__":
    unittest.main()
