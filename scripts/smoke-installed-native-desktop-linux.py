#!/usr/bin/env python3
"""Observe the installed production binary using X11 and AT-SPI, not app test hooks."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, closing, contextmanager
import ctypes
from datetime import datetime, timedelta, timezone
import errno
import fcntl
import hashlib
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import math
import os
from pathlib import Path
import re
import runpy
import select
import secrets
import signal
import socket
import sqlite3
import stat
import struct
import subprocess
import sys
import tempfile
from threading import Event, Thread, get_native_id
import time
from urllib.parse import urlencode

BINARY = Path("/usr/bin/relai-desktop")
LAUNCHER = Path("/usr/share/applications/com.relai.mcp.Native.desktop")
PACKAGE = "relai-mcp-native-cutover"
RELEASE_INPUT = False
WITHHELD_OBSERVER_ORIGIN = None
CANONICAL_RELEASE_OWNER = Path("/usr/libexec/rel-ai-mcp-launcher/relai-mcp")
NATIVE_UNAVAILABLE = "The installed native action could not complete this request."
SERVICE_ROOT = Path("/usr/libexec") / PACKAGE / "resources"
SERVICE_NODE = SERVICE_ROOT / "node-runtime/node"
SERVICE_ENTRY = SERVICE_ROOT / "bin/rel-ai-mcp-http.js"
LOOPBACK = "127.0.0.1"
SERVICE_PORT = 3333
DRAIN_TIMEOUT_S = 8
CLOSE_TIMEOUT_S = 15
PR_SET_CHILD_SUBREAPER = 36
PROJECT_ALIAS = "RelaiLinuxProjectsProof"
QUEUE_ALIAS = "RelaiLinuxProjectsQueueAlias"
QUEUE_MODULE = "src/workspaceQueueState.js"
QUEUE_WASM = "bin/relai-native/workspace-queue/project.wasm"
EXPECTED_TEXT = {"Configuration is healthy.", "1 configured project", PROJECT_ALIAS, "Access outside projects: On"}


def use_release_input_layout():
    global BINARY, LAUNCHER, PACKAGE, SERVICE_ROOT, SERVICE_NODE, SERVICE_ENTRY, RELEASE_INPUT
    RELEASE_INPUT = True
    BINARY = Path("/usr/bin/rel-ai-mcp")
    LAUNCHER = Path("/usr/share/applications/com.relai.mcp.desktop")
    PACKAGE = "rel-ai-mcp-launcher"
    SERVICE_ROOT = Path("/usr/libexec") / PACKAGE / "resources"
    SERVICE_NODE = SERVICE_ROOT / "node-runtime/node"
    SERVICE_ENTRY = SERVICE_ROOT / "bin/rel-ai-mcp-http.js"


def supervisor_command():
    command = [sys.executable, "-I", str(Path(__file__).resolve()), "--supervise-owned-desktop"]
    if RELEASE_INPUT:
        command.append("--release-input")
    return command


def match_ui(content, expected=EXPECTED_TEXT):
    # Accessible text may include siblings, but "11 configured projects"
    # must never satisfy the single configured project assertion.
    return {term for term in expected if re.search(
        r"(?<![A-Za-z0-9])" + re.escape(term)
        + (r"(?![A-Za-z0-9.])" if term.startswith("git version ") else r"(?![A-Za-z0-9])"), content)}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def require_disposable_ci():
    require(os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted" and os.geteuid() != 0
            and os.environ.get("DISPLAY") and os.environ.get("DBUS_SESSION_BUS_ADDRESS")
            and os.environ.get("GSETTINGS_BACKEND") == "memory",
            "This gate requires the disposable unprivileged hosted CI display and D-Bus session.")

def observer_namespace(pid="self"):
    info = Path(f"/proc/{pid}/ns/mnt").stat()
    return info.st_dev, info.st_ino


def private_mount_table(payload, *, masked=False):
    require(0 < len(payload) <= 4 * 1024 * 1024, "The observer mount table is unavailable.")
    targets = 0
    for row in payload.splitlines():
        fields = row.split()
        require(b"-" in fields, "Malformed observer mount table.")
        separator = fields.index(b"-")
        require(separator >= 6 and len(fields) >= separator + 4,
                "Malformed observer mount table.")
        require(not any(value.startswith((b"shared:", b"master:", b"propagate_from:"))
                        for value in fields[6:separator]),
                "The observer mount namespace is not private.")
        targets += fields[4] == os.fsencode(CANONICAL_RELEASE_OWNER)
    require(targets == int(masked), "Unexpected mount at the canonical owner path.")


def observer_mount_table():
    with Path("/proc/self/mountinfo").open("rb") as source:
        rows = source.read(4 * 1024 * 1024 + 1)
    require(0 < len(rows) <= 4 * 1024 * 1024, "The observer mount table is unavailable.")
    return rows


def proof_ci_guard():
    require_disposable_ci()
    repo, ref = "Kyne0328/rel-ai-chatgpt-web-harness", "refs/heads/rust-port"
    require(os.environ.get("GITHUB_REPOSITORY") == repo and os.environ.get("GITHUB_REF") == ref
            and os.environ.get("GITHUB_EVENT_NAME") == "push"
            and os.environ.get("GITHUB_WORKFLOW_REF") == f"{repo}/.github/workflows/rust-native-desktop-package.yml@{ref}",
            "Canonical withholding is restricted to the first-party native DEB push job.")


def require_observer_ancestry(outside):
    # An arbitrary PID in a different namespace is NOT an outside witness.
    # unshare --fork stays alive as the root parent of the unprivileged
    # observer (or an ancestor of its explicitly delegated fresh smoke).
    # Do not echo process arguments or accept name-only process identity.
    parent = os.getppid()
    saw_wrapper = False
    for _ in range(32):
        if parent == outside:
            break
        if parent < 2:
            break
        proc = Path("/proc") / str(parent)
        with (proc / "cmdline").open("rb") as f:
            prefix = f.read(80).split(b"\0")[:5]
        if prefix == [b"/usr/bin/unshare", b"--mount", b"--propagation", b"private", b"--fork"]:
            with (proc / "status").open("rb") as f:
                saw_wrapper |= bool(re.search(rb"(?m)^Uid:\s+0\s+0\s+0\s+0$", f.read(64 * 1024)))
        parent = process_identity(parent)[0]
    require(parent == outside and saw_wrapper, "The private observer was not created by its outside custodian.")


def verify_withheld_observer(origin, owned_pids=(), *, masked=False):
    proof_ci_guard()
    require(isinstance(origin, str) and re.fullmatch(r"[0-9]+(?::[0-9]+){5}", origin),
            "Missing outside observer custody.")
    pid, started, device, inode, uid, gid = map(int, origin.split(":"))
    require(pid > 1 and started > 0 and inode > 0 and uid == os.getuid() == os.geteuid() > 0
            and gid == os.getgid() == os.getegid() > 0,
            "Observer credentials differ from the unprivileged CI runner.")
    require(process_identity(pid)[1] == started and observer_namespace(pid) == (device, inode),
            "The outside observer identity changed.")
    require_observer_ancestry(pid)
    inside = observer_namespace()
    require(inside != (device, inode) and all(observer_namespace(item) == inside for item in owned_pids),
            "Read withholding requires the same app in a separate observer mount namespace.")
    private_mount_table(observer_mount_table(), masked=masked)
    return Path(f"/proc/{pid}/root") / CANONICAL_RELEASE_OWNER.relative_to("/")


def isolate_deb_observer(entry, arguments):
    """Opt-in CI re-exec; never run by default or from the product launcher."""
    proof_ci_guard()
    entry = Path(entry).resolve(strict=True)
    require(entry.parent == Path(__file__).resolve().parent and entry.name in {
        "smoke-installed-native-desktop-linux.py", "verify-linux-native-deb-upgrade.py"},
        "Unexpected DEB observer entrypoint.")
    require("--withheld-read-proof" in arguments and "--withheld-observer-origin" not in arguments,
            "Expected one outside observer entry.")
    origin = ":".join(map(str, (os.getpid(), process_identity(os.getpid())[1],
                               *observer_namespace(), os.getuid(), os.getgid())))
    # No product selection/debug/auth variable or saved bearer enters this
    # harness command. setpriv restores the ordinary runner before Python.
    allowed = ("HOME", "TMPDIR", "PATH", "DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS",
               "GSETTINGS_BACKEND", "LC_ALL", "GITHUB_ACTIONS", "RUNNER_ENVIRONMENT", "RUNNER_OS",
               "GITHUB_REPOSITORY", "GITHUB_REF", "GITHUB_EVENT_NAME", "GITHUB_WORKFLOW_REF",
               "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT", "GITHUB_SHA", "RUNNER_TEMP")
    environment = [f"{key}={os.environ[key]}" for key in allowed if key in os.environ]
    command = ["/usr/bin/sudo", "-n", "--", "/usr/bin/unshare", "--mount", "--propagation", "private", "--fork",
               "/usr/bin/setpriv", f"--reuid={os.getuid()}", f"--regid={os.getgid()}", "--init-groups",
               "--inh-caps=-all", "--ambient-caps=-all", "/usr/bin/env", "-i", *environment,
               "/usr/bin/python3", "-I", str(entry), *arguments, "--withheld-observer-origin", origin]
    return subprocess.run(command, stdin=subprocess.DEVNULL, check=False, timeout=1500).returncode


def enable_withheld_observer(origin):
    global WITHHELD_OBSERVER_ORIGIN
    verify_withheld_observer(origin)
    WITHHELD_OBSERVER_ORIGIN = origin


def same_owner_file(file, pin, sha256):
    info = file.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and info.st_nlink == 1
            and not info.st_mode & 0o022 and info.st_mode & 0o111
            and (info.st_dev, info.st_ino, info.st_size, info.st_mode) ==
                (pin.st_dev, pin.st_ino, pin.st_size, pin.st_mode)
            and digest(file) == sha256,
            "The canonical owner identity differs from the exact positive proof.")


def observer_mount_command(mask=None):
    # Always bind/unbind the single fixed target in THIS verified
    # observer's namespace; there is no target/command input on the CLI.
    arguments = (["/usr/bin/mount", "--bind", "--", str(mask), str(CANONICAL_RELEASE_OWNER)]
                 if mask is not None else ["/usr/bin/umount", "--", str(CANONICAL_RELEASE_OWNER)])
    result = subprocess.run(["/usr/bin/sudo", "-n", "--", "/usr/bin/nsenter",
                             f"--mount=/proc/{os.getpid()}/ns/mnt", "--", *arguments],
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            timeout=5, check=False)
    require(result.returncode == 0, "The private observer mount operation failed.")


def require_masked_owner(pin):
    current = CANONICAL_RELEASE_OWNER.lstat()
    require((current.st_dev, current.st_ino) == (pin.st_dev, pin.st_ino)
            and stat.S_ISREG(current.st_mode) and current.st_size == 0 and current.st_nlink == 1
            and current.st_uid == os.geteuid() and not current.st_mode & 0o777,
            "The namespace-local owner is not the pinned inert fixture.")


@contextmanager
def withheld_deb_owner(node_pid, owner):
    """Mask one file only in the verified test namespace; no package writes."""
    require(RELEASE_INPUT and WITHHELD_OBSERVER_ORIGIN is not None,
            "Canonical withholding requires an explicitly isolated release-input observer.")
    pin, sha256 = owner
    node_identity = process_identity(node_pid)
    desktop_pid = node_identity[0]
    desktop_identity = process_identity(desktop_pid)
    owned = (desktop_pid, node_pid)
    outside = verify_withheld_observer(WITHHELD_OBSERVER_ORIGIN, owned)
    same_owner_file(CANONICAL_RELEASE_OWNER, pin, sha256)
    same_owner_file(outside, pin, sha256)
    with tempfile.TemporaryDirectory(prefix="relai-deb-owner-mask-") as temporary:
        mask = Path(temporary) / "unavailable"
        mask.touch(mode=0o000, exist_ok=False)
        masked_pin = mask.lstat()
        attempted = False
        try:
            attempted = True
            observer_mount_command(mask)
            verify_withheld_observer(WITHHELD_OBSERVER_ORIGIN, owned, masked=True)
            require_masked_owner(masked_pin)
            same_owner_file(outside, pin, sha256)
            require(process_identity(node_pid) == node_identity and process_identity(desktop_pid) == desktop_identity,
                    "The app-owned service changed before the withheld requests.")
            yield
        finally:
            if attempted:
                # A failed/timed-out mount may still have taken effect. Inspect
                # the current private namespace, never guess from exit status.
                payload = observer_mount_table()
                target_rows = [row for row in payload.splitlines()
                               if len(row.split()) > 4 and row.split()[4] == os.fsencode(CANONICAL_RELEASE_OWNER)]
                if target_rows:
                    # A dead app is a failed proof, not a reason to abandon
                    # restoration of the mount we can independently identify.
                    verify_withheld_observer(WITHHELD_OBSERVER_ORIGIN, masked=True)
                    require_masked_owner(masked_pin)
                    observer_mount_command()
                verify_withheld_observer(WITHHELD_OBSERVER_ORIGIN)
                same_owner_file(CANONICAL_RELEASE_OWNER, pin, sha256)
                same_owner_file(outside, pin, sha256)
                require(process_identity(node_pid) == node_identity and process_identity(desktop_pid) == desktop_identity,
                        "The app-owned service changed during the withheld requests.")


BROWSER_HANDOFF_DENIALS = {
    721: ("browser-handoff-task", "BROWSER_SESSION_TASK_MISMATCH", "handoff"),
    722: ("browser-handoff", "NATIVE_ACTION_UNAVAILABLE", "handoff"),
    724: ("browser-handoff-user", "BROWSER_USER_CONTROL_ACTIVE", "snapshot"),
}


BROWSER_SCREENSHOT_DENIALS = {
    696: ("browser-wait-user", "BROWSER_USER_CONTROL_ACTIVE", "interact"),
    697: ("browser-screenshot-user", "BROWSER_USER_CONTROL_ACTIVE", "screenshot"),
    698: ("browser-screenshot-task", "BROWSER_SESSION_TASK_MISMATCH", "screenshot"),
    699: ("browser-screenshot", "NATIVE_ACTION_UNAVAILABLE", "screenshot"),
}


BROWSER_SNAPSHOT_DENIALS = {
    718: ("browser-snapshot-task", "BROWSER_SESSION_TASK_MISMATCH"),
    719: ("browser-snapshot", "NATIVE_ACTION_UNAVAILABLE"),
}


BROWSER_RESUME_DENIALS = {
    678: ("browser-resume-task", "BROWSER_SESSION_TASK_MISMATCH", "resume"),
    679: ("browser-resume", "NATIVE_ACTION_UNAVAILABLE", "resume"),
    681: ("browser-resume-handoff", "BROWSER_USER_CONTROL_ACTIVE", "snapshot"),
    683: ("browser-resume-handoff", "BROWSER_USER_CONTROL_ACTIVE", "snapshot"),
}


BROWSER_INTERACT_DENIALS = {
    672: ("browser-interact-task", "BROWSER_SESSION_TASK_MISMATCH"),
    673: ("browser-interact", "NATIVE_ACTION_UNAVAILABLE"),
    674: ("browser-interact-user", "BROWSER_USER_CONTROL_ACTIVE"),
    675: ("browser-interact", "NATIVE_ACTION_UNAVAILABLE"),
}
BROWSER_UPLOAD_DENIALS = {
    768: ("browser-upload-task", "BROWSER_SESSION_TASK_MISMATCH"),
    769: ("browser-upload", "NATIVE_ACTION_UNAVAILABLE"),
}


def require_withheld_reply(reply, kind, *, probe_id=None, expected_work_id=None):
    require(kind in ("read", "compose", "resource", "snapshot", "search", "exec", "replay", "checkpoint", "diff", "draft-pr", "restore", "commit", "push", "edit", "desktop-reveal", "tidy-plan", "tidy-run", "process-list", "process-read", "process-write", "process-start", "process-stop", "history", "diagnostics", "goal-status", "goal-pause", "goal-stop", "goal-resume", "goal-update", "result", "checks", "status", "http", "plan", "inspect", "computer-status", "computer-displays", "computer-batch", "computer-displays-unapproved", "computer-stop", "computer-approve-app", "computer-revoke-app", "browser-status", "browser-tabs", "browser-tabs-task", "browser-download", "browser-download-task", "browser-upload", "browser-upload-task", "browser-stop", "browser-stop-task", "browser-snapshot", "browser-snapshot-task", "browser-open-tab", "browser-open-tab-task", "browser-handoff", "browser-handoff-task", "browser-handoff-user", "browser-resume", "browser-resume-task", "browser-resume-handoff", "browser-start", "browser-screenshot", "browser-screenshot-task", "browser-screenshot-user", "browser-wait-user", "browser-interact", "browser-interact-task", "browser-interact-user", "ui-start", "ui-stop", "ui-viewport", "ui-snapshot", "ui-reload", "ui-screenshot", "ui-navigate", "ui-interact", "ui-console", "ui-network", "context", "inspect-symbol", "inspect-trace", "inspect-hover", "inspect-references", "inspect-definition", "inspect-implementation", "inspect-impact", "inspect-related", "inspect-architecture", "inspect-audit", "search-semantic", "work-stop", "work-finish", "work-complete", "work-cancel", "work-begin"), "Unknown withheld proof shape.")
    # Only the hard-coded harness probe ID, allowlisted refusal kind, and
    # fixed shape label reach CI. Do not include values or keys from the reply.
    probe = probe_id if type(probe_id) is int and 1 <= probe_id <= 9999 else "unknown"
    def envelope_failure(message, shape):
        return f"{message} (probe={probe}, kind={kind}, shape={shape})"

    if kind == "resource":
        error = reply.get("error", {})
        require("result" not in reply and isinstance(error, dict) and error.get("message") == NATIVE_UNAVAILABLE,
                envelope_failure("Withheld artifact redemption did not fail at the canonical owner.",
                                 "resource-result" if "result" in reply else "unexpected-rpc-error"))
        return
    result = reply.get("result", {})
    value = result.get("structuredContent", {}) if isinstance(result, dict) else None
    if "error" in reply:
        shape = "rpc-error"
    elif not isinstance(value, dict):
        shape = "malformed-tool-envelope"
    elif value.get("ok") is True:
        shape = "tool-success"
    elif result.get("isError") is not True:
        shape = "missing-tool-error"
    elif value.get("ok") is not False:
        shape = "missing-denied-body"
    else:
        try:
            text_only = all(item.get("type") == "text" for item in result.get("content", []))
        except (AttributeError, TypeError):
            text_only = False
        shape = None if text_only else "non-text-content"
    require(shape is None, envelope_failure("Unexpected withheld tool response.", shape))
    if kind == "desktop-reveal":
        require(probe in (807, 808, 809) and (probe != 808 or value.get("errorCode") == "NATIVE_ACTION_UNAVAILABLE")
                and not any(key in value for key in ("platform", "kind", "device", "inode", "uri")),
                "Refused Reveal disclosed a native selection or did not fail at the pinned owner.")
        return
    if kind == "process-start":
        require(not any(key in value for key in ("pid", "processId", "readiness", "reused", "input", "stdoutTail", "stderrTail"))
                and "managed-log-tail" not in json.dumps(reply),
                "Withheld Process Start disclosed input or reported a guest.")
    if kind == "process-stop":
        require(not any(key in value for key in ("duplicate", "terminationConfirmed", "metadataRevision",
                                                  "stdoutTail", "stderrTail"))
                and "managed-log-tail" not in json.dumps(reply), "Withheld Process Stop returned process data.")
    if kind == "process-write":
        require(not any(key in value for key in ("acceptedBytes", "resized", "inputDeliveryUnknown"))
                and "must not reach cat" not in json.dumps(reply),
                "Withheld Process Write disclosed input or reported a delivery.")
    if kind == "process-read":
        require(not any(key in value for key in ("stdout", "stderr", "metadataRevision", "stdoutBytes", "stderrBytes"))
                and "managed-log-tail" not in json.dumps(reply),
                "Withheld Process Read returned manager data.")
    if kind == "ui-start":
        require(not any(key in value for key in ("sessionId", "status", "origin", "statusCode", "title", "url",
                                                 "viewport", "browserEngine", "browserProduct", "allowedPorts", "createdAt"))
                and all(item.get("type") == "text" for item in result.get("content", [])),
                "Withheld UI Start disclosed session data or reported a browser.")
    if kind == "ui-reload":
        require(not any(key in value for key in ("sessionId", "status", "statusCode", "title", "url", "ordinal",
                                                 "timeoutMs", "profile", "browserEngine")),
                "Withheld UI Reload disclosed page data or reported a reload.")
    if kind == "ui-console":
        require(not any(key in value for key in ("sessionId", "url", "ordinal", "count", "cleared", "consoleEntries"))
                and "relai-owned-console-" not in json.dumps(reply),
                "Withheld UI Console disclosed or cleared console entries.")
    if kind == "ui-interact":
        require(not any(key in value for key in ("sessionId", "status", "target", "title", "url", "ordinal", "interaction",
                                                 "input", "key", "selectValue", "state", "interactionFacts", "timeoutMs"))
                and all(item.get("type") == "text" for item in result.get("content", [])),
                "Withheld UI Interact disclosed page data or reported a browser effect.")
    if kind == "ui-network":
        require(not any(key in value for key in ("networkEntries", "consoleEntries", "sessionId", "url", "title",
                                                 "count", "cleared", "maxEntries", "clear", "ordinal"))
                and not any(label in json.dumps(reply) for label in ("synthetic-network-private", "owned-network.js"))
                and all(item.get("type") == "text" for item in result.get("content", [])),
                "Withheld UI Network exposed captured data or reported a clear.")
    if kind == "ui-navigate":
        require(not any(key in value for key in ("sessionId", "status", "statusCode", "title", "url", "ordinal",
                                                 "route", "routeFacts", "timeoutMs", "profile", "browserEngine", "image")),
                "Withheld UI Navigate disclosed page data or reported navigation.")
    if kind == "ui-screenshot":
        require(not any(key in value for key in ("sessionId", "image", "viewport", "title", "url", "ordinal",
                                                 "fullPage", "profile", "browserEngine")),
                "Withheld UI Screenshot disclosed page data or pixels.")
    if kind == "ui-snapshot":
        require(not any(key in value for key in ("sessionId", "title", "snapshot", "url", "truncated",
                                                 "ordinal", "units", "maxUnits", "suffix", "browserEngine")),
                "Withheld UI Snapshot disclosed page data.")
    if kind == "ui-viewport":
        require(not any(key in value for key in ("sessionId", "status", "browserEngine", "url", "ordinal", "closeFailed",
                                                 "viewport", "width", "height")),
                "Withheld UI Viewport disclosed session metadata or reported a resize.")
    if kind == "ui-stop":
        require(not any(key in value for key in ("sessionId", "status", "browserEngine", "url", "ordinal", "closeFailed")),
                "Withheld UI Stop disclosed session metadata or reported a close.")
    if kind in ("browser-interact", "browser-interact-task", "browser-interact-user"):
        require(BROWSER_INTERACT_DENIALS.get(probe) == (kind, value.get("errorCode")) and not any(
            key in value for key in ("sessionId", "tabId", "activeTabId", "target", "interaction", "frames",
                                     "input", "key", "selectValue", "state", "timeoutMs", "by", "operandPresent",
                                     "title", "url", "snapshot", "profile", "handoff", "ordinal")),
            "Refused Browser Interact disclosed page data or reported an effect.")
        return
    if kind in ("browser-wait-user", "browser-screenshot-user", "browser-screenshot-task", "browser-screenshot"):
        spec = BROWSER_SCREENSHOT_DENIALS.get(probe)
        require(spec is not None and (kind, value.get("errorCode")) == spec[:2]
                and not any(key in value for key in ("image", "viewport", "sessionId", "tabId", "activeTabId",
                                                     "title", "url", "frames", "ordinal", "profile", "handoff",
                                                     "interaction", "target", "browserScreenshotRequest"))
                and "iVBORw0KGgo" not in json.dumps(reply),
                "Refused Browser Screenshot or gate witness used the wrong owner or disclosed pixels or metadata.")
        return
    if kind in ("browser-snapshot", "browser-snapshot-task"):
        require(BROWSER_SNAPSHOT_DENIALS.get(probe) == (kind, value.get("errorCode"))
                and not any(key in value for key in ("snapshot", "snapshotPrefix", "sessionId", "tabId", "activeTabId",
                                                     "title", "url", "frames", "units", "suffix", "ordinal", "maxUnits"))
                and not any(text in json.dumps(reply) for text in ("Browser semantic fixture", "layout-row-", "Layout marker")),
                "Refused Browser Snapshot used the wrong owner or disclosed its attributed page.")
        return
    if kind in ("browser-open-tab", "browser-open-tab-task"):
        probe_number, code = ((666, "BROWSER_SESSION_TASK_MISMATCH") if kind == "browser-open-tab-task" else
                              (667, "NATIVE_ACTION_UNAVAILABLE"))
        require(probe == probe_number and value.get("errorCode") == code
                and not any(key in value for key in (
                    "tabs", "tabId", "sessionId", "activeTabId", "count", "title", "url", "profile", "handoff",
                    "statusCode", "frames", "timeoutMs", "ordinal", "destination", "browserOpenTabRequest")),
                "Refused Browser Open Tab used the wrong owner or disclosed page data.")
        return
    if kind in ("browser-resume", "browser-resume-task", "browser-resume-handoff"):
        spec = BROWSER_RESUME_DENIALS.get(probe)
        require(spec is not None and kind == spec[0] and value.get("errorCode") == spec[1]
                and not any(key in value for key in ("sessionId", "tabId", "activeTabId", "handoff", "profile",
                                                     "status", "snapshot", "title", "url", "control", "turn", "ordinal")),
                envelope_failure("Browser Resume denial used the wrong owner or disclosed browser state.", "resume-scope"))
        return

    if kind in ("browser-stop", "browser-stop-task"):
        expected = ("BROWSER_SESSION_TASK_MISMATCH" if kind == "browser-stop-task"
                    else "NATIVE_ACTION_UNAVAILABLE")
        require(probe == (647 if kind == "browser-stop-task" else 648)
                and value.get("errorCode") == expected and not any(
            key in value for key in ("sessionId", "activeTabId", "tabId", "tabs", "profile", "handoff", "ordinal",
                                     "status", "title", "url", "closeFailed")),
            "Refused Browser Stop used an unexpected owner or disclosed browser data.")
        return

    if kind == "browser-start":
        require(probe == 709 and value.get("errorCode") == "NATIVE_ACTION_UNAVAILABLE"
                and not any(key in value for key in (
                    "sessionId", "activeTabId", "tabId", "viewport", "url", "title", "tabs", "browserEngine",
                    "profile", "handoff", "browserProduct", "reused", "statusCode", "createdAt", "frames",
                    "ordinal", "scheme", "timeoutMs", "browserStartRequest")),
                "Withheld Browser Start used the wrong owner or disclosed a prospective session.")
        return
    if kind in ("browser-tabs", "browser-tabs-task"):
        expected = "BROWSER_SESSION_TASK_MISMATCH" if kind == "browser-tabs-task" else "NATIVE_ACTION_UNAVAILABLE"
        require(value.get("errorCode") == expected and not any(
            key in value for key in ("tabs", "tabId", "sessionId", "activeTabId", "count", "title", "url")),
            "Refused Browser Tabs used the wrong owner or disclosed inventory data.")
        return
    if kind in ("browser-handoff", "browser-handoff-task", "browser-handoff-user"):
        spec = BROWSER_HANDOFF_DENIALS.get(probe)
        require(spec is not None and kind == spec[0] and value.get("errorCode") == spec[1]
                and not any(key in value for key in ("sessionId", "tabId", "activeTabId", "handoff", "reason",
                                                     "profile", "status", "url", "title", "snapshot", "frames", "ordinal")),
                envelope_failure("Browser Handoff denial used the wrong owner, gate, or leaked control data.",
                                 "handoff-scope"))
        return
    if kind in ("browser-download", "browser-download-task"):
        expected = "BROWSER_SESSION_TASK_MISMATCH" if kind == "browser-download-task" else "NATIVE_ACTION_UNAVAILABLE"
        require(probe == (778 if kind == "browser-download-task" else 779)
                and value.get("errorCode") == expected and not any(
            key in value for key in ("sessionId", "tabId", "activeTabId", "sha256", "bytes", "suggestedFilename",
                                      "target", "url", "path", "filenameSha256", "changed")),
            "Refused Browser Download used the wrong owner or disclosed file data.")
        return
    if kind in ("browser-upload", "browser-upload-task"):
        require(probe in BROWSER_UPLOAD_DENIALS and BROWSER_UPLOAD_DENIALS[probe] == (kind, value.get("errorCode"))
                and not any(key in value for key in ("sessionId", "tabId", "activeTabId", "title", "url", "path",
                                                    "frames", "interaction", "bytes", "target", "dev", "ino")),
                "Refused Browser Upload returned assignment or source metadata.")
        return
    if kind == "browser-status":
        require(not any(key in value for key in ("activeSessionCount", "sessions", "sessionId", "activeTabId",
                                                  "tabs", "handoff", "profile", "browserEngine", "slot", "ordinal"))
                and "chromium" not in json.dumps(reply),
                "Withheld Browser status returned a session inventory.")
    if expected_work_id is not None:
        require((probe_id, kind) in ((534, "computer-approve-app"), (535, "computer-revoke-app"))
                and isinstance(expected_work_id, str)
                and re.fullmatch(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}", expected_work_id) is not None,
                "Unexpected scoped Computer refusal fixture.")
    if kind in ("computer-stop", "computer-approve-app", "computer-revoke-app"):
        # The queue enters "running" before a non-Exec handler checks
        # availability. Only that admission timeline may report execution.
        timeline = value.get("timeline")
        details = value.get("errorDetails")
        code = "NATIVE_ACTION_UNAVAILABLE"
        facts = {"executed": True, "deadlineKind": "admission", "terminationCertainty": "unknown", "timeline": timeline}
        require(isinstance(timeline, dict) and timeline.get("phase") == "running"
                and timeline.get("errorCode") == code and timeline.get("executed") is True
                and timeline.get("deadlineKind") == "admission" and timeline.get("terminationCertainty") == "unknown"
                and value.get("executed") is True and value.get("retryable") is False
                and isinstance(details, dict) and details.get("executed") is True and details.get("retryable") is False
                and value == {"ok": False, "errorCode": code, "error": NATIVE_UNAVAILABLE, "retryable": False, **facts,
                              "errorDetails": {"code": code, "source": "rel-ai-mcp", "operation": "write",
                                               "retryable": False, "requiresUserConfirmation": False,
                                               "allowedAlternatives": [], **facts,
                                               **({"taskId": expected_work_id} if expected_work_id else {})}},
                envelope_failure("Withheld Computer action returned a session effect or private metadata.",
                                 "computer-scope-mismatch"))
    if kind in ("computer-displays", "computer-batch", "computer-displays-unapproved"):
        require(not any(key in value for key in ("displays", "results", "image", "count", "engine")),
                "A refused display disclosure returned metadata.")
        expected = "COMPUTER_APP_APPROVAL_REQUIRED" if kind == "computer-displays-unapproved" else "NATIVE_ACTION_UNAVAILABLE"
        require(value.get("errorCode") == expected, "Computer Displays did not refuse at its expected authority boundary.")
        return
    if kind == "computer-status":
        require(not any(key in value for key in ("enabled", "available", "platform", "engine", "displays",
                                                  "approvedApps", "controlling", "lockedBy", "lockSince", "banner"))
                and "@midscene/computer" not in json.dumps(reply),
                "Withheld Computer status returned adapter or session information.")
    if kind in ("inspect-definition", "inspect-implementation"):
        require(not any(key in value for key in ("implementations", "implementationCount", "definitions",
                                                  "definitionCount", "nativeDefinitions", "index",
                                                  "fallbackResultKind", "intelligence", "symbol", "providerStatus"))
                and "installed-symbol.js" not in json.dumps(reply) and "typescript-native" not in json.dumps(reply),
                "Withheld Inspect returned a location, native row or provider metadata.")
    if kind == "inspect-impact":
        require(not any(key in value for key in ("definitions", "references", "referenceCount", "calls", "seeds",
                                                  "impactedPaths", "impactedPathCount", "affectedTests", "importEdges",
                                                  "index", "intelligence", "symbol", "validationCommands"))
                and "relaiInstalledSymbol" not in json.dumps(reply) and "installed-symbol.js" not in json.dumps(reply),
                "Withheld Inspect Impact returned graph rows or workspace metadata.")
    if kind == "inspect-related":
        require(not any(key in value for key in ("files", "snippets", "strategy", "index", "matchCount",
                                                  "retrieval", "intelligence"))
                and "installed-symbol.js" not in json.dumps(reply) and "tree-sitter" not in json.dumps(reply),
                "Withheld Related returned an indexed row or retrieval metadata.")
    if kind == "inspect-architecture":
        require(not any(key in value for key in ("modules", "index", "architecture", "entryPoints", "summary", "hotspots", "intelligence"))
                and "installed-symbol.js" not in json.dumps(reply) and "bounded-file-graph" not in json.dumps(reply),
                "Withheld Architecture returned an indexed graph or summary.")
    if kind == "search-semantic":
        require(not any(key in value for key in ("results", "snippets", "strategy", "index", "resultCount",
                                                  "retrieval", "fingerprint", "positions"))
                and "installed-symbol.js" not in json.dumps(reply) and "tree-sitter" not in json.dumps(reply),
                "Withheld Semantic search returned indexed data or retrieval metadata.")
    if kind == "inspect-audit":
        require(not any(key in value for key in ("modules", "index", "architecture", "entryPoints", "summary",
                                                  "hotspots", "intelligence", "readiness", "diagnosticCommands"))
                and not any(term in json.dumps(reply) for term in ("installed-symbol.js", "audit-fast", "make:Doctor")),
                "Withheld Audit returned a graph or diagnostic readiness.")
    if kind == "inspect-references":
        require(not any(key in value for key in ("items", "intelligence", "definitions", "symbol", "index",
                                                  "matchCount", "referenceCount", "callCount", "providerStatus"))
                and "relaiInstalledSymbol" not in json.dumps(reply) and "installed-symbol.js" not in json.dumps(reply),
                "Withheld References returned a location or structural answer.")
    if kind == "inspect-hover":
        require(not any(key in value for key in ("hover", "intelligence", "definitions", "symbol",
                                                  "index", "fallbackResultKind", "providerStatus"))
                and "relaiInstalledSymbol" not in json.dumps(reply),
                "Withheld Hover returned a provider or structural answer.")
    if kind == "inspect-trace":
        require(not any(key in value for key in ("definitions", "references", "definitionPaths", "indirectImpact",
                                                 "directCallers", "recommendedReadOrder", "summary", "index",
                                                 "intelligence", "symbol", "relatedSymbols", "importEdges"))
                and "installed-symbol.js" not in json.dumps(reply) and "relaiInstalledSymbol" not in json.dumps(reply),
                "Withheld Trace returned a structural result or graph metadata.")
    if kind == "inspect-symbol":
        require(not any(key in value for key in ("definitions", "references", "definitionCount", "referenceCount",
                                                  "callCount", "index", "intelligence", "symbol"))
                and "installed-symbol.js" not in json.dumps(reply),
                "Withheld Inspect returned structural symbol data.")
    if kind == "inspect":
        require(not any(key in value for key in ("diagnosticCommands", "diagnostics", "diagnosticsExecuted",
                                                  "validationCommands", "languageServers", "languages", "facts", "index"))
                and "make:Doctor" not in json.dumps(reply),
                "Withheld Inspect returned readiness or graph data.")
    if kind == "http":
        require(not any(key in value for key in ("responseBytes", "reachable", "statusCode", "title", "finalUrl")),
                "Withheld configured HTTP validation returned a response.")
    if kind == "checks":
        require(not any(key in value for key in ("checks", "commands", "results", "validationStatus"))
                and "InstalledChecksFixture" not in json.dumps(reply),
                "Withheld validation Checks returned a result or command output.")
    if kind == "diagnostics":
        require(not any(key in value for key in ("diagnostics", "results", "commands", "diagnosticCount"))
                and "InstalledDiagnosticFixture" not in json.dumps(reply),
                "Withheld Diagnostics returned command output or findings.")
    if kind == "process-list":
        require("processes" not in value and "count" not in value,
                "Withheld Process List returned manager data.")
    if kind == "snapshot":
        require(not any(key in value for key in ("root", "files", "fileCount", "skipped", "manifests",
                                                  "manifestContents", "skills", "projectInstructions"))
                and "read-proof." not in json.dumps(reply),
                "Withheld Snapshot returned project data.")
    if kind == "tidy-run":
        require(not any(key in value for key in ("applied", "appliedCount", "changedFiles", "mutationEffect"))
                and "tidy-owned.txt" not in json.dumps(reply), "Withheld Tidy Run reported an effect.")
    if kind == "tidy-plan":
        require(not any(key in value for key in ("planId", "candidates", "skipped", "candidateCount", "expiresAt"))
                and "tidy-owned.txt" not in json.dumps(reply), "Withheld Tidy Plan returned a result.")
    if kind == "edit":
        require(not any(key in value for key in ("content", "oldSha256", "newSha256", "plannerPath", "changedFiles",
                                                  "possibleChangedFiles", "writeId", "recipes", "editOpen", "editPrepare"))
                and not value.get("changed") and value.get("mutationEffect", "none") == "none",
                "Withheld Edit reported a file effect.")
    if kind == "restore":
        require(not any(key in value for key in ("exitCode", "stdout", "stderr", "possibleChangedFiles"))
                and "ReplayFixture" not in json.dumps(reply), "Withheld Restore returned Git output.")
    if kind == "commit":
        require(not any(key in value for key in ("commit", "committed", "head", "indexReconciled", "statusAfter"))
                and value.get("errorCode") == "NATIVE_ACTION_UNAVAILABLE", "Withheld Commit reported a mutation.")
    if kind == "push":
        require(not any(key in value for key in ("push", "remote", "branch", "setUpstream", "mutationEffect"))
                and value.get("errorCode") == "NATIVE_ACTION_UNAVAILABLE", "Withheld Push reported a remote effect.")
    if kind == "draft-pr":
        require(not any(key in value for key in ("body", "title", "changedFiles", "changedFileCount", "draftOnly",
                                                  "diff", "revisions", "fileList", "remoteChanged"))
                and "Review baseline." not in json.dumps(reply),
                "Withheld local PR draft returned text or repository data.")
    if kind == "diff":
        require(not any(key in value for key in ("diff", "diffJson", "reviewedFiles", "reviewHash",
                                                  "statusEntries", "sensitiveReview"))
                and "ReplayFixture" not in json.dumps(reply), "Withheld Diff disclosed project data.")
    if kind == "checkpoint":
        require(not any(key in value for key in ("checkpointId", "createdAt", "checkpointJson", "payloadSha256",
                                                  "diff", "reviewedFiles", "replayed"))
                and "ReplayFixture" not in json.dumps(reply),
                "Withheld Checkpoint returned an issuance receipt or disclosed review data.")
    if kind == "replay":
        require(not any(key in value for key in ("diff", "reviewedFiles", "payloadSha256", "replayJson", "replayed"))
                and "ReplayFixture" not in json.dumps(reply),
                "Withheld Replay returned a saved review.")
    if kind in ("goal-pause", "goal-stop", "goal-resume", "goal-update"):
        require(not any(key in value for key in ("goalActive", "revision", "objective", "chatLink", "state",
                                                  "historyRevision", "goalMutation", "dispatchReceipt"))
                and "Forbidden change" not in json.dumps(reply)
                and "Pause the installed" not in json.dumps(reply)
                and "Observe the stopped installed" not in json.dumps(reply),
                "Withheld Goal mutation disclosed private or controller state.")
    if kind == "goal-status":
        require(not any(key in value for key in ("goalActive", "modeAcknowledgement", "chatLink", "historyRevision"))
                and "Observe the stopped installed" not in json.dumps(reply),
                "Withheld Goal Status disclosed a saved goal.")
    if kind == "work-begin":
        require(not any(key in value for key in ("work_id", "plan", "modeAcknowledgement", "epoch", "owner",
                                                  "workspaceBinding", "identity", "dispatchReceipt")),
                "Withheld Begin returned a grant or Work data.")
    if kind == "work-cancel":
        require(not any(key in value for key in ("cancelledAt", "terminalReason", "processCleanup", "duplicate",
                                                  "stopRequest", "stopReceipt")),
                "Withheld Work Cancel returned controller state.")
    if kind in ("work-finish", "work-complete"):
        require(not any(key in value for key in ("completionKnown", "completionSource", "iterationCompleted",
                                                  "duplicate", "finishRequest", "finishFacts", "processCleanup")),
                "Withheld Work closure returned a result.")
    if kind == "work-stop":
        require(not any(key in value for key in ("stoppedOperationIds", "stoppedOperationCount", "duplicate",
                                                 "stopRequest", "stopReceipt")), "Withheld Work Stop returned a result.")
    if kind == "context":
        require(not any(key in value for key in ("bootstrap", "activeRelatedWork", "objective", "title", "intent",
                                                  "workspaceBinding", "recoveredTask", "manifestContents"))
                and "Installed Read route fixture" not in json.dumps(reply), "Withheld Work Context disclosed data.")
    if kind == "plan":
        require(not any(key in value for key in ("task", "plan", "completionKnown"))
                and "Withheld replacement" not in json.dumps(reply),
                "Withheld Work Plan disclosed a replacement or completion.")
    if kind == "status":
        require(not any(key in value for key in ("task", "backgroundOperation", "backgroundOperations",
                                                  "operationCursor", "workspaceAliases", "stdoutOutputRef"))
                and "spill_" not in json.dumps(reply) and "Installed Read route fixture" not in json.dumps(reply),
                "Withheld Work Status returned task or operation data.")
    if kind == "result":
        require(not any(key in value for key in ("backgroundOperation", "backgroundOperations", "stdoutOutputRef"))
                and "spill_" not in json.dumps(reply), "Withheld Work Result returned an operation or output.")
    if kind == "history":
        require(not any(key in value for key in ("tasks", "entries", "cursor", "historyRevision"))
                and "Installed Read route fixture" not in json.dumps(reply),
                "Withheld history returned a task or activity.")
    if kind == "search":
        require(not any(key in value for key in ("matches", "results", "files", "queries", "matchCount"))
                and "InstalledSearchFixture" not in json.dumps(reply),
                "Withheld text Search leaked a result or fixture content.")
    if kind == "exec":
        require(value.get("errorCode") == "NATIVE_ACTION_OWNER_UNAVAILABLE"
                and value.get("executed") is False and value.get("retryable") is False
                and not value.get("stdout") and not value.get("stdoutOutputRef"),
                "Withheld Exec did not fail before starting the guest.")
        return
    if kind == "compose":
        require(not any(key in value for key in ("calls", "outputs", "compositionId", "compositionOutputRef")),
                "Withheld Compose entered a coordinator or returned data.")
    require(value.get("ok") is False and value.get("errorCode") == "NATIVE_ACTION_UNAVAILABLE"
            and value.get("error") == NATIVE_UNAVAILABLE
            and not any(key in value for key in ("items", "contents", "blob", "resourceLink", "resourceUri")),
            "Withheld Read used the wrong owner or returned data.")


def compact_work_proof(result, work, *, expected_workspace=PROJECT_ALIAS):
    # Public compact status puts plan and status inside task, not at the
    # envelope level. Do not let two missing values compare as evidence.
    value = result.get("structuredContent", {})
    task = value.get("task", {})
    plan = task.get("plan", {})
    scope_matches = ("workspace" not in value if expected_workspace is None
                     else value.get("workspace") == {"alias": expected_workspace})
    require(value.get("ok") is True and value.get("work_id") == work and scope_matches
            and isinstance(task.get("status"), str) and task["status"]
            and type(plan.get("revision")) is int and plan["revision"] >= 1
            and isinstance(plan.get("steps"), list) and len(plan["steps"]) == 1
            and plan["steps"][0].get("id") == "read",
            "The same authorized Work did not return its compact plan and status.")
    return value["work_id"], task["status"], plan


def become_subreaper():
    # Linux PR_SET_CHILD_SUBREAPER, scoped to the one test supervisor.
    # Its only original child is the packaged app, not X11, D-Bus or a shell.
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(PR_SET_CHILD_SUBREAPER, ctypes.c_ulong(1), 0, 0, 0) != 0:
        errno = ctypes.get_errno()
        raise OSError(errno, os.strerror(errno))


def wait_owned_desktop(process, timeout):
    # This dedicated subreaper starts exactly one direct child, the desktop.
    # Work Stop can orphan an already-exited guest while the UI is still open.
    # Peek first: Popen alone must collect the authoritative desktop status.
    deadline = time.monotonic() + timeout
    reaped = 0
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise subprocess.TimeoutExpired(process.args, timeout)
        exited = os.waitid(os.P_ALL, 0, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        if exited is None:
            time.sleep(min(0.01, remaining))
        elif exited.si_pid == process.pid:
            return process.wait(timeout=remaining), reaped
        else:
            # The kernel returned an exited child of this supervisor, never
            # a live descendant or a process identified by a name or path.
            pid, _ = os.waitpid(exited.si_pid, os.WNOHANG)
            require(pid == exited.si_pid, "Adopted child changed during desktop supervision.")
            reaped += 1


def drain_adopted_children(timeout):
    began = time.monotonic()
    count = 0
    # waitpid can only reap an exited child owned by this supervisor.
    # Even descendants in another session are adopted here as they detach.
    while True:
        try:
            pid, _ = os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:  # ECHILD: no still-running or exited descendants left
            return count, round((time.monotonic() - began) * 1000)
        if pid:
            count += 1
        if time.monotonic() - began >= timeout:
            raise RuntimeError(f"Installed app still has owned subprocesses after {timeout}s; no signals sent.")
        if not pid:
            time.sleep(0.025)


def proc_identity(directory):
    # Linux /proc/pid/stat fields 4 and 22, after the parenthesized command.
    stat = (directory / "stat").read_bytes().rpartition(b") ")[2].split()
    return int(stat[1]), int(stat[19])


def process_identity(pid):
    return proc_identity(Path(f"/proc/{pid}"))


READ_LOG_LIMIT = 1024 * 1024
READ_TRACE_PREFIX = b"RELAI_DEB_READ_DISPATCH="
# A single private, ordered stream and EOF under the existing supervisor.
# These are opaque join keys, not an independent source of package identity.
TRACE_BINDINGS = {
    READ_TRACE_PREFIX: ("relai_read:default", 7),
    b"RELAI_DEB_EXEC_DISPATCH=": ("relai_exec:default", 1),
    b"RELAI_DEB_SNAPSHOT_DISPATCH=": ("relai_snapshot:default", 10),
    b"RELAI_DEB_SEARCH_DISPATCH=": ("relai_search:text", 10),
    b"RELAI_DEB_REPLAY_DISPATCH=": ("relai_changes:replay", 2),
    b"RELAI_DEB_CHECKPOINT_DISPATCH=": ("relai_changes:checkpoint", 2),
    b"RELAI_DEB_DIFF_DISPATCH=": ("relai_changes:diff", 4),
    b"RELAI_DEB_PROCESS_LIST_DISPATCH=": ("relai_process:list", 10),
    b"RELAI_DEB_PROCESS_READ_DISPATCH=": ("relai_process:read", 10),
    b"RELAI_DEB_PROCESS_WRITE_DISPATCH=": ("relai_process:write", 2),
    b"RELAI_DEB_PROCESS_START_DISPATCH=": ("relai_process:start", 1),
    b"RELAI_DEB_PROCESS_STOP_DISPATCH=": ("relai_process:stop", 2),
    b"RELAI_DEB_HISTORY_DISPATCH=": ("relai_work:history", 3),
    b"RELAI_DEB_VALIDATE_HTTP_DISPATCH=": ("relai_validate:http", 2),
    b"RELAI_DEB_CHECKS_DISPATCH=": ("relai_validate:checks", 2),
    b"RELAI_DEB_DIAGNOSTICS_DISPATCH=": ("relai_validate:diagnostics", 2),
    b"RELAI_DEB_RESULT_DISPATCH=": ("relai_work:result", 16),
    b"RELAI_DEB_STATUS_DISPATCH=": ("relai_work:status", 27),
    b"RELAI_DEB_GOAL_STATUS_DISPATCH=": ("relai_work:goal_status", 2),
    b"RELAI_DEB_GOAL_PAUSE_DISPATCH=": ("relai_work:goal_pause", 2),
    b"RELAI_DEB_GOAL_STOP_DISPATCH=": ("relai_work:goal_stop", 4),
    b"RELAI_DEB_GOAL_RESUME_DISPATCH=": ("relai_work:goal_resume", 2),
    b"RELAI_DEB_GOAL_UPDATE_DISPATCH=": ("relai_work:goal_update", 3),
    b"RELAI_DEB_TIDY_RUN_DISPATCH=": ("relai_changes:tidy_run", 2),
    b"RELAI_DEB_TIDY_PLAN_DISPATCH=": ("relai_changes:tidy_plan", 2),
    b"RELAI_DEB_BEGIN_DISPATCH=": ("relai_work:begin", 11),
    b"RELAI_DEB_PLAN_DISPATCH=": ("relai_work:plan", 2),
    b"RELAI_DEB_BROWSER_STATUS_DISPATCH=": ("relai_browser:status", 2),
    b"RELAI_DEB_BROWSER_TABS_DISPATCH=": ("relai_browser:tabs", 2),
    b"RELAI_DEB_BROWSER_OPEN_TAB_DISPATCH=": ("relai_browser:open_tab", 2),
    b"RELAI_DEB_BROWSER_STOP_DISPATCH=": ("relai_browser:stop", 2),
    b"RELAI_DEB_BROWSER_CLOSE_TAB_DISPATCH=": ("relai_browser:close_tab", 1),
    b"RELAI_DEB_BROWSER_HANDOFF_DISPATCH=": ("relai_browser:handoff", 1),
    b"RELAI_DEB_BROWSER_NAVIGATE_DISPATCH=": ("relai_browser:navigate", 1),
    b"RELAI_DEB_BROWSER_SCREENSHOT_DISPATCH=": ("relai_browser:screenshot", 2),
    b"RELAI_DEB_BROWSER_SNAPSHOT_DISPATCH=": ("relai_browser:snapshot", 2),
    b"RELAI_DEB_BROWSER_RESUME_DISPATCH=": ("relai_browser:resume", 1),
    b"RELAI_DEB_BROWSER_START_DISPATCH=": ("relai_browser:start", 3),
    b"RELAI_DEB_BROWSER_DOWNLOAD_DISPATCH=": ("relai_browser:download", 1),
    b"RELAI_DEB_BROWSER_UPLOAD_DISPATCH=": ("relai_browser:upload", 1),
    b"RELAI_DEB_BROWSER_INTERACT_DISPATCH=": ("relai_browser:interact", 2),
    b"RELAI_DEB_COMPUTER_STATUS_DISPATCH=": ("relai_computer:status", 2),
    b"RELAI_DEB_COMPUTER_BATCH_DISPATCH=": ("relai_computer:batch", 2),
    b"RELAI_DEB_DESKTOP_REVEAL_DISPATCH=": ("relai_desktop:reveal_path", 2),
    b"RELAI_DEB_DESKTOP_OPEN_PATH_DISPATCH=": ("relai_desktop:open_path", 2),
    b"RELAI_DEB_DESKTOP_APPLICATION_DISPATCH=": ("relai_desktop:launch_application", 2),
    b"RELAI_DEB_DESKTOP_OPEN_URI_DISPATCH=": ("relai_desktop:open_uri", 4),
    b"RELAI_DEB_COMPUTER_DISPLAYS_DISPATCH=": ("relai_computer:displays", 2),
    b"RELAI_DEB_COMPUTER_STOP_DISPATCH=": ("relai_computer:stop", 1),
    b"RELAI_DEB_COMPUTER_APPROVE_APP_DISPATCH=": ("relai_computer:approve_app", 1),
    b"RELAI_DEB_COMPUTER_REVOKE_APP_DISPATCH=": ("relai_computer:revoke_app", 1),
    b"RELAI_DEB_INSPECT_DIAGNOSTICS_DISPATCH=": ("relai_inspect:diagnostics", 1),
    b"RELAI_DEB_CONTEXT_DISPATCH=": ("relai_work:context", 1),
    b"RELAI_DEB_INSPECT_SYMBOL_DISPATCH=": ("relai_inspect:symbol", 1),
    b"RELAI_DEB_INSPECT_DEFINITION_DISPATCH=": ("relai_inspect:definition", 1),
    b"RELAI_DEB_INSPECT_IMPLEMENTATION_DISPATCH=": ("relai_inspect:implementation", 1),
    b"RELAI_DEB_INSPECT_TRACE_DISPATCH=": ("relai_inspect:trace", 1),
    b"RELAI_DEB_INSPECT_IMPACT_DISPATCH=": ("relai_inspect:impact", 1),
    b"RELAI_DEB_INSPECT_RELATED_DISPATCH=": ("relai_inspect:related", 1),
    b"RELAI_DEB_SEARCH_SEMANTIC_DISPATCH=": ("relai_search:semantic", 1),
    b"RELAI_DEB_INSPECT_AUDIT_DISPATCH=": ("relai_inspect:audit", 1),
    b"RELAI_DEB_INSPECT_ARCHITECTURE_DISPATCH=": ("relai_inspect:architecture", 1),
    b"RELAI_DEB_INSPECT_HOVER_DISPATCH=": ("relai_inspect:hover", 1),
    b"RELAI_DEB_WORK_STOP_DISPATCH=": ("relai_work:stop", 2),
    b"RELAI_DEB_WORK_FINISH_DISPATCH=": ("relai_work:finish", 2),
    b"RELAI_DEB_WORK_COMPLETE_DISPATCH=": ("relai_work:complete", 2),
    b"RELAI_DEB_INSPECT_REFERENCES_DISPATCH=": ("relai_inspect:references", 2),
    b"RELAI_DEB_COMMIT_DISPATCH=": ("relai_publish:commit", 2),
    b"RELAI_DEB_PUSH_DISPATCH=": ("relai_publish:push", 1),
    b"RELAI_DEB_EDIT_DISPATCH=": ("relai_edit:default", 2),
    b"RELAI_DEB_RESTORE_DISPATCH=": ("relai_changes:restore", 2),
    b"RELAI_DEB_DRAFT_PR_DISPATCH=": ("relai_publish:draft_pr", 2),
    b"RELAI_DEB_WORK_CANCEL_DISPATCH=": ("relai_work:cancel", 2),
    b"RELAI_DEB_COMPOSE_DISPATCH=": ("relai_compose:default", 2),
    b"RELAI_DEB_UI_STOP_DISPATCH=": ("relai_ui:stop", 1),
    b"RELAI_DEB_UI_VIEWPORT_DISPATCH=": ("relai_ui:viewport", 1),
    b"RELAI_DEB_UI_SNAPSHOT_DISPATCH=": ("relai_ui:snapshot", 1),
    b"RELAI_DEB_UI_RELOAD_DISPATCH=": ("relai_ui:reload", 1),
    b"RELAI_DEB_UI_SCREENSHOT_DISPATCH=": ("relai_ui:screenshot", 1),
    b"RELAI_DEB_UI_INTERACT_DISPATCH=": ("relai_ui:interact", 1),
    b"RELAI_DEB_UI_NAVIGATE_DISPATCH=": ("relai_ui:navigate", 1),
    b"RELAI_DEB_UI_START_DISPATCH=": ("relai_ui:start", 1),
    b"RELAI_DEB_UI_CONSOLE_DISPATCH=": ("relai_ui:console", 2),
    b"RELAI_DEB_UI_NETWORK_DISPATCH=": ("relai_ui:network", 2),
}
# Each of these two serialized public requests has one outer coordinator
# and exactly one nested action. Neither PID nor dispatch order is inferred.
COMPOSE_PROBES = (14, 52)
# A nested child cannot satisfy its caller's dispatch, even for the same PID pin.
COORDINATED_PROBES = {**dict.fromkeys(COMPOSE_PROBES, "relai_compose:default"), 661: "relai_computer:batch"}
# Register every additional successful request at its fixed position. A
# missing action, extra dispatch or reused process must fail the entire proof.
STATUS_OBSERVATIONS = (17, 31, 33, 43, 65, 83, 92, 100, 103, 122, 140, 141, 142, 152, 181, 221, 261, 271, 275, 291, 311, 371, 381, 391, 411, 421, 431)
ADDITIONAL_ACTION_PROBES = {
    12: "relai_work:begin",
    30: "relai_work:begin",
    112: "relai_work:begin",
    114: "relai_work:begin",
    192: "relai_work:begin",
    194: "relai_work:begin",
    302: "relai_work:begin",
    322: "relai_work:begin",
    350: "relai_work:begin",
    352: "relai_work:begin",
    440: "relai_work:begin",
    **dict.fromkeys(STATUS_OBSERVATIONS, "relai_work:status"),
    26: "relai_exec:default",
    40: "relai_snapshot:default",
    41: "relai_snapshot:default",
    50: "relai_search:text",
    51: "relai_search:text",
    52: "relai_search:text",
    53: "relai_search:text",
    60: "relai_changes:replay",
    61: "relai_changes:replay",
    64: "relai_changes:checkpoint",
    66: "relai_changes:checkpoint",
    130: "relai_changes:diff",
    131: "relai_changes:diff",
    132: "relai_changes:diff",
    133: "relai_changes:diff",
    330: "relai_publish:draft_pr",
    331: "relai_publish:draft_pr",
    460: "relai_changes:restore",
    461: "relai_changes:restore",
    480: "relai_publish:commit",
    481: "relai_publish:commit",
    490: "relai_publish:push",
    162: "relai_edit:default",
    485: "relai_edit:default",
    160: "relai_changes:tidy_plan",
    161: "relai_changes:tidy_plan",
    470: "relai_changes:tidy_run",
    471: "relai_changes:tidy_run",
    170: "relai_work:plan",
    171: "relai_work:plan",
    70: "relai_process:list",
    71: "relai_process:list",
    73: "relai_process:start",
    74: "relai_process:read",
    75: "relai_process:read",
    78: "relai_process:read",
    230: "relai_process:write",
    231: "relai_process:write",
    232: "relai_process:read",
    360: "relai_process:stop",
    361: "relai_process:stop",
    80: "relai_work:history",
    81: "relai_work:history",
    82: "relai_work:history",
    90: "relai_validate:diagnostics",
    91: "relai_validate:diagnostics",
    101: "relai_work:result",
    102: "relai_work:result",
    104: "relai_work:result",
    110: "relai_work:goal_status",
    111: "relai_work:goal_status",
    120: "relai_validate:checks",
    121: "relai_validate:checks",
    150: "relai_validate:http",
    151: "relai_validate:http",
    180: "relai_inspect:diagnostics",
    182: "relai_work:result",
    190: "relai_work:goal_pause",
    191: "relai_work:goal_pause",
    200: "relai_computer:status",
    201: "relai_computer:status",
    510: "relai_computer:stop",
    210: "relai_work:context",
    220: "relai_inspect:symbol",
    222: "relai_work:result",
    250: "relai_work:stop",
    251: "relai_work:stop",
    320: "relai_work:cancel",
    321: "relai_work:cancel",
    351: "relai_work:finish",
    353: "relai_work:finish",
    354: "relai_work:complete",
    355: "relai_work:complete",
    260: "relai_inspect:hover",
    262: "relai_work:result",
    270: "relai_inspect:references",
    272: "relai_work:result",
    274: "relai_inspect:references",
    276: "relai_work:result",
    290: "relai_inspect:definition",
    292: "relai_work:result",
    240: "relai_work:goal_stop",
    241: "relai_work:goal_stop",
    242: "relai_work:goal_stop",
    243: "relai_work:goal_stop",
    280: "relai_work:goal_resume",
    281: "relai_work:goal_resume",
    300: "relai_work:goal_update",
    301: "relai_work:goal_update",
    303: "relai_work:goal_update",
    310: "relai_inspect:implementation",
    312: "relai_work:result",
    340: "relai_browser:status",
    341: "relai_browser:status",
    370: "relai_inspect:trace",
    372: "relai_work:result",
    380: "relai_inspect:impact",
    382: "relai_work:result",
    390: "relai_inspect:related",
    392: "relai_work:result",
    410: "relai_inspect:audit",
    412: "relai_work:result",
    420: "relai_inspect:architecture",
    422: "relai_work:result",
    430: "relai_search:semantic",
    432: "relai_work:result",
    520: "relai_ui:stop",
    521: "relai_ui:start",
    550: "relai_ui:viewport",
    620: "relai_ui:interact",
    632: "relai_ui:console",
    633: "relai_ui:console",
    630: "relai_ui:network",
    631: "relai_ui:network",
    700: "relai_browser:start",
    701: "relai_browser:start",
    644: "relai_browser:start",
    645: "relai_browser:open_tab",
    654: "relai_browser:open_tab",
    640: "relai_browser:tabs",
    646: "relai_browser:stop",
    703: "relai_browser:stop",
    668: "relai_browser:close_tab",
    720: "relai_browser:handoff",
    680: "relai_browser:navigate",
    677: "relai_browser:resume",
    770: "relai_browser:download",
    760: "relai_browser:upload",
    766: "relai_browser:interact", 767: "relai_browser:interact",
    727: "relai_browser:tabs",
    530: "relai_computer:approve_app",
    690: "relai_browser:screenshot", 691: "relai_browser:screenshot",
    710: "relai_browser:snapshot", 711: "relai_browser:snapshot",
    660: "relai_computer:displays",
    661: "relai_computer:displays",
    780: "relai_computer:batch",
    536: "relai_computer:revoke_app",
    570: "relai_ui:snapshot",
    580: "relai_ui:reload",
    590: "relai_ui:screenshot",
    600: "relai_ui:navigate",
}
READ_TRACE = re.compile(
    rb"([1-9][0-9]{0,9}) (tools/call|resources/read) "
    rb"([0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})\n"
)


def private_read_dispatches(log):
    # Read once, after the real owner and its log reader have drained. A cap,
    # malformed line, missing EOF or second stream cannot become a partial pass.
    require(len(log) <= READ_LOG_LIMIT, "The installed desktop log exceeded its proof bound.")
    frames = []
    ended, counts = False, {}
    for line in log.splitlines(keepends=True):
        prefixes = [prefix for prefix in TRACE_BINDINGS if prefix in line]
        if not prefixes:
            continue
        require(not ended and len(prefixes) == 1 and line.startswith(prefixes[0]),
                "The installed Read observation stream was ambiguous.")
        prefix = prefixes[0]
        binding, limit = TRACE_BINDINGS[prefix]
        payload = line[len(prefix):]
        if prefix == READ_TRACE_PREFIX and payload == b"end\n":
            ended = True
            continue
        hit = READ_TRACE.fullmatch(payload)
        counts[binding] = counts.get(binding, 0) + 1
        require(hit and counts[binding] <= limit and int(hit[1]) <= 2147483647
                and (prefix == READ_TRACE_PREFIX or hit[2] == b"tools/call")
                and (binding not in ("relai_browser:stop", "relai_browser:tabs", "relai_browser:interact")
                     or all(frame[2] != hit[3].decode("ascii") for frame in frames))
                and (binding not in ("relai_browser:tabs", "relai_browser:interact")
                     or all(frame[0] != int(hit[1]) for frame in frames)),
                "The installed action dispatch frame was invalid.")
        frames.append([int(hit[1]), hit[2].decode("ascii"), hit[3].decode("ascii"), binding])
    require(ended, "The installed Read observation stream did not drain.")
    return frames


def verify_read_dispatches(observations, frames, *, withheld, pending_start=False, pending_exec=False):
    # Each serialized call already witnessed one fstat/hash-verified child.
    # Bind the host's independently validated private receipt to that exact
    # process, not just to a total or an elapsed-time stderr slice.
    probes = [13, 27, 14, 15, 16] + ([23] if withheld else []) + [32]
    actions = {number: name for number, name in ADDITIONAL_ACTION_PROBES.items()
               if withheld or number not in (17, 140)}
    # The actual #73 response selects this branch, not the observed children
    # or emitted frames. Missing both the child and frame must still fail.
    if pending_start:
        require(actions.get(104) == "relai_work:result", "Missing Start retrieval probe.")
    else:
        actions.pop(104, None)
    require(all((number in STATUS_OBSERVATIONS and binding == "relai_work:status")
                or (number in (170, 171) and binding == "relai_work:plan")
                or (number == 26 and binding == "relai_exec:default")
                or (number in (40, 41) and binding == "relai_snapshot:default")
                or (50 <= number < 60 and binding == "relai_search:text")
                or (number in (60, 61) and binding == "relai_changes:replay")
                or (number in (64, 66) and binding == "relai_changes:checkpoint")
                or (number in (130, 131, 132, 133) and binding == "relai_changes:diff")
                or (number in (480, 481) and binding == "relai_publish:commit")
                or (number == 490 and binding == "relai_publish:push")
                or (number in (460, 461) and binding == "relai_changes:restore")
                or (number in (330, 331) and binding == "relai_publish:draft_pr")
                or (number in (162, 485) and binding == "relai_edit:default")
                or (number in (160, 161) and binding == "relai_changes:tidy_plan")
                or (number in (470, 471) and binding == "relai_changes:tidy_run")
                or (number in (70, 71) and binding == "relai_process:list")
                or (number == 73 and binding == "relai_process:start")
                or ((74 <= number < 80 or number == 232) and binding == "relai_process:read")
                or (number in (230, 231) and binding == "relai_process:write")
                or (number in (360, 361) and binding == "relai_process:stop")
                or (number in (80, 81, 82) and binding == "relai_work:history")
                or (number in (90, 91) and binding == "relai_validate:diagnostics")
                or (number in (101, 102, 104, 182, 222, 262, 272, 276, 292, 312, 372, 382, 392, 412, 422, 432) and binding == "relai_work:result")
                or (number in (110, 111) and binding == "relai_work:goal_status")
                or (number in (12, 30, 112, 114, 192, 194, 302, 322, 350, 352, 440) and binding == "relai_work:begin")
                or (number in (120, 121) and binding == "relai_validate:checks")
                or (number in (150, 151) and binding == "relai_validate:http")
                or (number in (340, 341) and binding == "relai_browser:status")
                or (number == 520 and binding == "relai_ui:stop")
                or (number == 521 and binding == "relai_ui:start")
                or (number == 550 and binding == "relai_ui:viewport")
                or (number == 620 and binding == "relai_ui:interact")
                or (number in (632, 633) and binding == "relai_ui:console")
                or (number in (630, 631) and binding == "relai_ui:network")
                or (number in (645, 654) and binding == "relai_browser:open_tab")
                or (number in (700, 701, 644) and binding == "relai_browser:start")
                or (number in (640, 727) and binding == "relai_browser:tabs")
                or (number in (646, 703) and binding == "relai_browser:stop")
                or (number == 668 and binding == "relai_browser:close_tab")
                or (number == 720 and binding == "relai_browser:handoff")
                or (number == 680 and binding == "relai_browser:navigate")
                or (number in (690, 691) and binding == "relai_browser:screenshot")
                or (number in (710, 711) and binding == "relai_browser:snapshot")
                or (number == 677 and binding == "relai_browser:resume")
                or (number == 770 and binding == "relai_browser:download")
                or (number == 760 and binding == "relai_browser:upload")
                or (number in (766, 767) and binding == "relai_browser:interact")
                or (number == 570 and binding == "relai_ui:snapshot")
                or (number == 580 and binding == "relai_ui:reload")
                or (number == 590 and binding == "relai_ui:screenshot")
                or (number == 600 and binding == "relai_ui:navigate")
                or (number in (200, 201) and binding == "relai_computer:status")
                or (number == 510 and binding == "relai_computer:stop")
                or (number == 530 and binding == "relai_computer:approve_app")
                or (number == 780 and binding == "relai_computer:batch")
                or (number in (660, 661) and binding == "relai_computer:displays")
                or (number == 536 and binding == "relai_computer:revoke_app")
                or (number == 180 and binding == "relai_inspect:diagnostics")
                or (number in (190, 191) and binding == "relai_work:goal_pause")
                or (number == 210 and binding == "relai_work:context")
                or (number == 220 and binding == "relai_inspect:symbol")
                or (number in (270, 274) and binding == "relai_inspect:references")
                or (number == 290 and binding == "relai_inspect:definition")
                or (number == 380 and binding == "relai_inspect:impact")
                or (number == 310 and binding == "relai_inspect:implementation")
                or (number == 370 and binding == "relai_inspect:trace")
                or (number == 390 and binding == "relai_inspect:related")
                or (number == 410 and binding == "relai_inspect:audit")
                or (number == 420 and binding == "relai_inspect:architecture")
                or (number == 430 and binding == "relai_search:semantic")
                or (number == 260 and binding == "relai_inspect:hover")
                or (number in (240, 241, 242, 243) and binding == "relai_work:goal_stop")
                or (number in (280, 281) and binding == "relai_work:goal_resume")
                or (number in (300, 301, 303) and binding == "relai_work:goal_update")
                or (number in (250, 251) and binding == "relai_work:stop")
                or (number in (320, 321) and binding == "relai_work:cancel")
                or (number in (351, 353) and binding == "relai_work:finish")
                or (number in (354, 355) and binding == "relai_work:complete")
                for number, binding in actions.items()), "Invalid installed action probe assignments.")
    # The two real issuances precede rollback/owner-loss and immutable Replay.
    # Public Status supplies #100's producer, checks owner loss and its
    # restoration (#17/#140), then precedes the projectless first Read.
    first = [12, 13, 26, 27, 100, 14, 15, 16, 64, 66, 130, 131, 132, 133, 160, 162, 161, 470, 471, 330, 331, 460, 461, 485, 480, 481, 490, 112, 240, 170, 171, 17, 140, 23, 30, 31, 32]
    # Only the actual #26 running response may move the existing scoped
    # Result ahead of the cursor. Never infer the schedule from the frames.
    if pending_exec:
        require(actions.get(26) == "relai_exec:default" and actions.get(101) == "relai_work:result"
                and actions.get(100) == "relai_work:status", "Missing pending Exec retrieval probes.")
        first.insert(first.index(27), 101)
    # Stop issues the two Status fixtures, and separately confirms the two
    # Pause commits. Each Stop has its own private dispatch and child.
    # Explicit Resume is observed only after the stopped Status readback.
    # Each prior issuer is also an independently selected and observed Begin.
    probe_order = {104: (74, -1), 114: (110, -2), 192: (190, -1), 194: (191, -1), 322: (320, -1),
                  241: (110, -1), 242: (190, 1), 243: (191, 1), 280: (110, 1), 281: (111, 1),
                  300: (110, 2), 301: (111, 2), 302: (111, 3), 303: (111, 4), 521: (520, -11), 550: (520, -10), 620: (520, -9), 570: (520, -8), 580: (520, -7), 590: (520, -6), 600: (520, -5), 632: (520, -4), 633: (520, -3), 630: (520, -2), 631: (520, -1),
                  700: (520, 0.25), 701: (520, 0.5), 703: (520, 0.5625), 644: (520, 0.625), 645: (520, 0.75), 640: (520, 1), 690: (520, 1, 1), 691: (520, 1, 2), 710: (520, 1, 3), 711: (520, 1, 4), 668: (520, 3), 654: (520, 3.25), 680: (520, 3.5), 720: (520, 4), 677: (520, 5), 770: (520, 5.5), 760: (520, 5.75), 646: (520, 6), 660: (530, 1), 661: (530, 2), 780: (530, 3)}
    if 727 in actions:
        require(actions.get(640) == actions[727] == "relai_browser:tabs"
                and actions.get(766) == actions.get(767) == "relai_browser:interact",
                "The complete installed browser custody schedule must retain both independent Tabs and Interact probes.")
        # The latest full fixture observes the existing two-tab inventory
        # immediately before the mask and observes the same inventory after.
        probe_order.update({766: (520, 5.8), 767: (520, 5.81),
                            640: (520, 5.82), 727: (520, 5.83)})
    # The two live writes and their readback must precede the stopped tail.
    remaining = sorted(set(actions) - set(first), key=lambda n: (74, n) if n in (230, 231, 232, 360, 361) else probe_order.get(n, (n, 0)))
    scheduled = [n for n in first if n in probes or n in actions] + remaining
    require([row[0] for row in observations] == scheduled
            and isinstance(frames, list) and len(frames) == len(scheduled) + sum(n in COORDINATED_PROBES for n in scheduled)
            and all(isinstance(frame, list) and len(frame) == 4 for frame in frames),
            "The installed action proof is missing a required request or private dispatch.")
    pids, correlations = set(), set()
    cursor = 0
    for probe, method, observed in observations:
        grouped = probe in COORDINATED_PROBES
        expected = {actions.get(probe, "relai_read:default")}
        if grouped:
            expected.add(COORDINATED_PROBES[probe])
        count = 2 if grouped else 1
        witnessed = observed if grouped else (observed,)
        joined = frames[cursor:cursor + count]
        cursor += count
        require(isinstance(witnessed, tuple) and len(witnessed) == count
                and all(type(pid) is int and pid > 0 for pid in witnessed)
                and len(set(witnessed)) == count and set(witnessed) == {frame[0] for frame in joined}
                and len(expected) == count and expected == {frame[3] for frame in joined},
                f"Action probe {probe} did not have the expected pinned owner set.")
        if grouped and probe == 661:
            require([row[3] for row in joined] == ["relai_computer:displays", "relai_computer:batch"],
                    "The nested Displays must finish before its Batch coordinator.")
        for child, emitted_method, correlation, _binding in joined:
            require(child not in pids and correlation not in correlations
                    and emitted_method == method == ("resources/read" if probe == 16 else "tools/call"),
                    f"Action probe {probe} did not have a unique matching canonical dispatch.")
            pids.add(child)
            correlations.add(correlation)
    return probes


def first_work_read_window(value, source, source_sha, expected):
    """Verify #32's distinct, per-run UTF-8 CRLF line, not the earlier #13/#23 response."""
    items = value.get("items")
    size, returned = source.stat().st_size, len(expected.encode("utf-8"))
    require(value.get("ok") is True and value.get("workspace") == PROJECT_ALIAS
            and type(value.get("requestedCount")) is int and type(value.get("returnedCount")) is int
            and value["requestedCount"] == value["returnedCount"] == 1
            # The compact HTTP connector prunes empty top-level arrays.
            and value.get("skipped", []) == [] and value.get("truncated", False) is False
            and expected.endswith("\r\n") and not expected.isascii()
            and isinstance(items, list) and len(items) == 1 and isinstance(items[0], dict),
            "The first Work Read did not return one complete file for its authorized workspace.")
    item = items[0]
    require(size > 17 * 1024 * 1024 and item.get("type") == "file" and item.get("path") == source.name
            and item.get("bytes") == size and item.get("returnedBytes") == returned
            and item.get("sha256") == source_sha == digest(source) and item.get("content") == expected
            and item.get("lineCount") == 4 and item.get("truncated") is False
            and item.get("lineRange") == {"startLine": 3, "endLine": 3, "totalLines": 4},
            "The first Work Read did not preserve its exact streamed line, byte counts and full-file digest.")
    return size, returned


def report_installed_read(proof, receipt, owner, archive, lifecycle):
    observations, pending_start, pending_exec, first_window = proof
    probes = verify_read_dispatches(observations, receipt.get("read_frames"),
                                   pending_start=pending_start, pending_exec=pending_exec,
                                   withheld=WITHHELD_OBSERVER_ORIGIN is not None)
    pin, service_sha = owner
    same_owner_file(CANONICAL_RELEASE_OWNER, pin, service_sha)
    verifier = runpy.run_path(str(Path(__file__).with_name("verify-linux-native-deb-upgrade.py")))
    archive_sha = verifier["verify_build_artifact"](archive)
    # The Rust supervisor reduced each complete, exact-schema dispatch to
    # its method and join keys. Those private keys never enter CI output.
    read_method = next(method for key, method, _ in observations if key == probes[0])
    dispatch = {"entrypoint": "installed-production-default", "method": read_method,
                "transport": "streamable-http", "routedBinding": "relai_read:default",
                "handler": "rust", "implementationCrate": "relai-mcp", "usedLegacyFallback": False,
                "serviceSha256": service_sha, "releaseArtifactSha256": archive_sha}
    print("RELAI_INSTALLED_DEB_READ_DISPATCH=" + json.dumps({
        "lifecycle": lifecycle, "verifiedProbes": probes, "productionDispatch": dispatch,
    }, separators=(",", ":")), flush=True)
    if RELEASE_INPUT and WITHHELD_OBSERVER_ORIGIN is not None:
        # Only the existing push-only, masked-owner gate may emit this observation.
        # Archive evidence only after *both* lifecycles and the hosted job pass.
        proof_ci_guard()
        candidate = os.environ.get("GITHUB_SHA", "")
        run, attempt = os.environ.get("GITHUB_RUN_ID", ""), os.environ.get("GITHUB_RUN_ATTEMPT", "")
        require(re.fullmatch(r"[0-9a-f]{40}", candidate)
                and all(re.fullmatch(r"[1-9][0-9]{0,19}", number) for number in (run, attempt))
                and subprocess.check_output(["/usr/bin/git", "--no-replace-objects", "rev-parse", "--verify", "HEAD^{commit}"],
                                            cwd=Path(__file__).resolve().parents[1], timeout=5).strip() == candidate.encode(),
                "Installed Read smoke lacks exact push provenance.")
        require(lifecycle in ("fresh", "upgrade") and receipt.get("code") == receipt.get("rust_bootstraps") == 0
                and {13, 17, 23, 30, 31, 32, 33, 140} <= {key for key, method, _ in observations if method == "tools/call"}
                and 32 in probes and isinstance(first_window, tuple) and len(first_window) == 3
                and all(type(n) is int for n in first_window),
                "The installed Read smoke requires the complete first-bind and restored-owner observations.")
        size, returned, revision_delta = first_window
        require(size > 17 * 1024 * 1024 and 0 < returned <= 1000 and revision_delta == 1,
                "Invalid first Work Read measurements.")
        print("RELAI_INSTALLED_DEB_READ_POSITIVE_SMOKE=" + json.dumps({
            "stage": 3, "kind": "positive-production-shaped-smoke", "gate": "installed-deb-first-work-range-read",
            "binding": "relai_read:default", "lifecycle": lifecycle, "candidateCommit": candidate,
            "runId": run, "runAttempt": attempt, "linuxServiceSha256": service_sha,
            "productionDispatch": {**dispatch, "implementationCrate": "crates/relai-mcp"},
            "firstWorkProbes": [30, 31, 32, 33], "readProbe": 32, "sourceBytes": size, "returnedBytes": returned,
            "verifiedWindow": "line-3-utf8-crlf-whole-file-sha256", "persistedPlanRevisionDelta": revision_delta,
            "sameAppOwnerWithheld": {"read": 18, "restoredRead": 23, "workUnchanged": 140},
        }, separators=(",", ":")), flush=True)
    for prefix, (binding, _) in TRACE_BINDINGS.items():
        verified = sorted(key for key, _, _ in observations
                          if ADDITIONAL_ACTION_PROBES.get(key) == binding or COORDINATED_PROBES.get(key) == binding)
        if verified:
            marker = prefix.decode("ascii").replace("RELAI_DEB_", "RELAI_INSTALLED_DEB_")
            print(marker + json.dumps({
                "lifecycle": lifecycle, "verifiedProbes": verified,
                "productionDispatch": {**dispatch, "method": "tools/call", "routedBinding": binding},
            }, separators=(",", ":")), flush=True)
    print(f"RELAI_INSTALLED_DEB_CANONICAL_READ=work read compose artifact-issue artifact-redeem sha256={service_sha}",
          flush=True)


# The parent consumes the PID line before launch and waits for the supervisor
# to exit before reading the final receipt. Keep that whole ASCII line (LF
# included) within Linux PIPE_BUF, even as additional actions join the proof.
SUPERVISOR_RECEIPT_LIMIT = 4096


# Both ends run this same private verifier. At 152 dispatches v2 needed
# 4102 bytes. The v3 UUID elision removes only the checked version nibble.
# v4 omits the zero high PID bit. v5 omits the zero high binding bit
# from the closed table of at most 64 bindings. v6 omits only the UUIDv4
# variant's checked high bits (10), retaining both variable variant bits.
# v7 numbers the explicit method/binding pairs the private log can emit.
SUPERVISOR_ROW_BITS = 31 + 122 + 6  # PID, UUIDv4 minus fixed bits, route
SUPERVISOR_UUID_VARIANT_TAIL_BITS = 62
# Both ends run this same smoke file; no persisted or public wire reader.
# Invert ceil(5 * ceil(N * 159 / 8) / 4) using the minimum LF-inclusive
# envelope. Even the smallest 164-row receipt would take 4099 bytes.
SUPERVISOR_MIN_ENVELOPE = len('[0,0,0,0.0,"v7:000:",0]\n')
SUPERVISOR_FRAME_CAPACITY = (SUPERVISOR_RECEIPT_LIMIT - SUPERVISOR_MIN_ENVELOPE) * 4 // 5
SUPERVISOR_MAX_ROWS = SUPERVISOR_FRAME_CAPACITY * 8 // SUPERVISOR_ROW_BITS
# V8 adds room for the two Console calls without changing the pipe limit.
# Its two two-bit block prefixes hold the common high PID bits for ordinary
# rows and separate Compose coordinators respectively. Each row keeps its
# PID suffix, UUIDv4 and exact method/binding ordinal.
SUPERVISOR_PID_PREFIX_BITS = 2
SUPERVISOR_COMPACT_ROW_BITS = SUPERVISOR_ROW_BITS - SUPERVISOR_PID_PREFIX_BITS
SUPERVISOR_COMPACT_MAX_ROWS = SUPERVISOR_MAX_ROWS + 1
# Tabs needs exactly one new pair and one more proof row. In V9 both
# existing groups share four PID bits, and every pair has seven bits.
# Retain the V7/V8 codebook byte-for-byte and append only this exact pair.
SUPERVISOR_TABS = ("tools/call", "relai_browser:tabs")
SUPERVISOR_TABS_PID_PREFIX_BITS = 4
SUPERVISOR_TABS_MAX_ROWS = SUPERVISOR_COMPACT_MAX_ROWS + 1
# V10 adds one Push and two Displays rows within the same 4096-byte line.
# Keep the two PID cohorts, sharing seven rather than four high bits. Both
# cohorts still reconstruct full 31-bit PIDs; the encoder proves each prefix
# is shared or fails closed. New rows still carry seven independent route bits.
SUPERVISOR_V10_ROUTES = (("tools/call", "relai_publish:push"), ("tools/call", "relai_computer:displays"))
SUPERVISOR_V10_PID_PREFIX_BITS = 7
SUPERVISOR_V10_MAX_ROWS = SUPERVISOR_TABS_MAX_ROWS + 3
# The next closed browser/network pairs share the same 7-bit route domain.
# V11 subtracts each cohort's exact minimum PID instead of requiring a
# common coarse prefix. The two full minima and minimal shared delta width
# are encoded in the same fixed-width block. A wide span still fails closed.
SUPERVISOR_V11_ROUTES = (
    ("tools/call", "relai_browser:navigate"), ("tools/call", "relai_browser:close_tab"),
    ("tools/call", "relai_browser:stop"), ("tools/call", "relai_browser:start"),
    ("tools/call", "relai_browser:handoff"), ("tools/call", "relai_ui:network"),
)
SUPERVISOR_V11_MAX_ROWS = SUPERVISOR_V10_MAX_ROWS + 8
SUPERVISOR_V11_HEADER_BITS = 5 + 2 * 31
# At 182+ frames V11's common PID span can exceed the line limit. V12
# encodes the exact successive signed PID differences, including negative
# jumps, without assuming monotone allocation, a namespace, or request order.
SUPERVISOR_V12_ROUTES = (
    ("tools/call", "relai_browser:snapshot"), ("tools/call", "relai_browser:screenshot"),
    ("tools/call", "relai_browser:resume"), ("tools/call", "relai_browser:open_tab"),
    ("tools/call", "relai_browser:interact"), ("tools/call", "relai_browser:upload"),
    ("tools/call", "relai_browser:download"), ("tools/call", "relai_computer:batch"),
    ("tools/call", "relai_desktop:open_uri"),
    ("tools/call", "relai_desktop:reveal_path"),
    ("tools/call", "relai_desktop:open_path"),
    ("tools/call", "relai_desktop:launch_application"),
)
SUPERVISOR_V12_MAX_ROWS = SUPERVISOR_V11_MAX_ROWS + 12
# Only dense V12 receipts need this strictly bounded private representation.
# A versioned row allowance is not an action/probe allowance: the installed
# observer still joins every row to its exact independent request and process.
SUPERVISOR_V13_MIN_ROWS = SUPERVISOR_V12_MAX_ROWS - 2
SUPERVISOR_V13_MAX_ROWS = SUPERVISOR_V12_MAX_ROWS + 4
# All printable ASCII digits that JSON emits without escapes. The leading
# sentinel bit retains zero bytes and makes the packed byte length unambiguous.
SUPERVISOR_BASE93 = "".join(chr(i) for i in range(32, 127) if chr(i) not in ('"', "\\"))
SUPERVISOR_BASE93_DIGITS = {character: digit for digit, character in enumerate(SUPERVISOR_BASE93)}
# The Read marker alone allows resources/read. Each ordinal carries both
# fields; the consumer never reconstructs either from a probe or position.
SUPERVISOR_ROUTES = tuple(("tools/call", binding) for binding, _ in TRACE_BINDINGS.values()
                          if ("tools/call", binding) not in (SUPERVISOR_TABS, *SUPERVISOR_V10_ROUTES, *SUPERVISOR_V11_ROUTES, *SUPERVISOR_V12_ROUTES)) + (
    ("resources/read", "relai_read:default"),
)
SUPERVISOR_UUID = re.compile(r"([0-9a-f]{8})([0-9a-f]{4})(4[0-9a-f]{3})([89ab][0-9a-f]{3})([0-9a-f]{12})")


def supervisor_pid_layout(observed):
    cohorts = ([], [])
    for pid, coordinator in observed:
        cohorts[int(coordinator)].append(pid)
    bases = tuple(min(group, default=0) for group in cohorts)
    width = max(max(group, default=0) - base for group, base in zip(cohorts, bases)).bit_length()
    return bases, width


def supervisor_pid_stride(pids):
    # The lower median only centers deltas, it is never a PID witness.
    # A constant 33+ thread/job stride must be as cheap as a one-PID step.
    steps = sorted(b - a for a, b in zip(pids, pids[1:]))
    return steps[(len(steps) - 1) // 2] if steps else 0


def supervisor_base93_encode(raw):
    value = (1 << (8 * len(raw))) | int.from_bytes(raw, "big")
    encoded = []
    while value:
        value, digit = divmod(value, 93)
        encoded.append(SUPERVISOR_BASE93[digit])
    return "".join(reversed(encoded))


def supervisor_base93_decode(payload):
    require(payload and payload[0] != SUPERVISOR_BASE93[0], "Noncanonical supervisor Base93 digits.")
    value = 0
    # The caller has already bounded the whole ASCII line before JSON decode.
    for character in payload:
        digit = SUPERVISOR_BASE93_DIGITS.get(character)
        require(digit is not None, "Invalid supervisor Base93 digit.")
        value = value * 93 + digit
    bits = value.bit_length() - 1
    require(bits >= 0 and bits % 8 == 0, "Malformed supervisor Base93 sentinel.")
    return (value ^ (1 << bits)).to_bytes(bits // 8, "big")


def supervisor_pid_deltas(rows, *, v13_wire=False):
    # Signed 32-bit stride and full 31-bit origin, then ZigZag residuals in
    # canonical little-endian six-bit groups with a continuation flag.
    pids = [int(row[:8], 16) for row in rows]
    stride = supervisor_pid_stride(pids)
    prefix = ((stride & 0xffffffff) << 31) | pids[0]
    width = 63
    deltas = [pid - previous - stride for previous, pid in zip(pids, pids[1:])]
    # One flag per residual, saving the whole seven-bit group for each zero.
    # A tie always keeps the original varints; neither mode changes the PID.
    sparse = v13_wire and 7 * deltas.count(0) > len(deltas)
    if v13_wire:
        prefix |= int(sparse) << width
        width += 1
    for delta in deltas:
        value = delta * 2 if delta >= 0 else -delta * 2 - 1
        if sparse:
            prefix = (prefix << 1) | int(value != 0)
            width += 1
            if not value:
                continue
        while True:
            value, chunk = divmod(value, 64)
            prefix = (prefix << 7) | (64 if value else 0) | chunk
            width += 7
            if not value:
                break
    return prefix, width


def read_supervisor_pid_deltas(packed, raw_bits, count, row_bits, *, v13_wire=False):
    left = raw_bits - 63 - int(v13_wire)
    require(left >= count * row_bits, "Malformed supervisor PID sequence.")
    header = packed >> left
    sparse = v13_wire and bool(header >> 63)
    header &= (1 << 63) - 1
    stride = (header >> 31) - ((header >> 62) << 32)
    pids = [header & 0x7fffffff]
    require(pids[0], "Malformed dispatch PID.")
    zeros = 0
    for _ in range(1, count):
        value = 0
        nonzero = True
        if sparse:
            left -= 1
            require(left >= count * row_bits, "Malformed supervisor PID sequence.")
            nonzero = bool((packed >> left) & 1)
        if nonzero:
            for shift in range(0, 33, 6):
                left -= 7
                require(left >= count * row_bits, "Malformed supervisor PID sequence.")
                chunk = (packed >> left) & 127
                value |= (chunk & 63) << shift
                if chunk < 64:
                    require(not shift or chunk, "Noncanonical supervisor PID sequence.")
                    break
            else:
                raise RuntimeError("Malformed supervisor PID sequence.")
            require(not sparse or value, "Noncanonical supervisor PID zero.")
        zeros += not value
        pid = pids[-1] + stride + ((value >> 1) ^ -(value & 1))
        require(1 <= pid <= 2147483647, "Malformed dispatch PID.")
        pids.append(pid)
    require(supervisor_pid_stride(pids) == stride, "Noncanonical supervisor PID stride.")
    require(not v13_wire or sparse == (7 * zeros > count - 1), "Noncanonical supervisor PID zero mode.")
    return pids, raw_bits - left


def supervisor_binding_codec(receipt, *, decoding, compact_pids=False, tabs_wire=False, v10_wire=False,
                             v11_wire=False, v12_wire=False, v13_wire=False):
    require(isinstance(receipt, dict), "The final supervisor receipt was not an object.")
    require(len(set(SUPERVISOR_ROUTES)) == len(SUPERVISOR_ROUTES) <= 64,
            "The installed action receipt was ambiguous.")
    modes = (compact_pids, tabs_wire, v10_wire, v11_wire, v12_wire, v13_wire)
    require(all(type(mode) is bool for mode in modes) and sum(modes) <= (0 if decoding else 1),
            "The supervisor wire mode was ambiguous.")
    frames = receipt.get("read_frames")
    if frames is None:
        return receipt
    # Restore/remove variant bits just above the low 62 UUID bits, including
    # the variant's low two bits. The encode path validates the full UUID first.
    tail = SUPERVISOR_UUID_VARIANT_TAIL_BITS
    tail_mask = (1 << tail) - 1
    # One base85 block of ordered fixed-width rows.
    if decoding:
        require(isinstance(frames, str) and len(frames) <= SUPERVISOR_RECEIPT_LIMIT and frames.isascii(),
                "Malformed supervisor frame sequence.")
        header = re.match(r"v(7|8|9|10|11|12|13):([0-9]{3}):", frames)
        require(header is not None, "Malformed supervisor frame sequence.")
        compact_pids = header[1] == "8"
        tabs_wire = header[1] == "9"
        v10_wire = header[1] == "10"
        v11_wire = header[1] == "11"
        v12_wire = header[1] == "12"
        v13_wire = header[1] == "13"
    delta_pids = v12_wire or v13_wire
    if tabs_wire or v10_wire or v11_wire or delta_pids:
        require(len(SUPERVISOR_ROUTES) == 64 and SUPERVISOR_TABS not in SUPERVISOR_ROUTES,
                "The installed action receipt was ambiguous.")
        route_table = SUPERVISOR_ROUTES + (SUPERVISOR_TABS,)
        group_bits, max_rows = SUPERVISOR_TABS_PID_PREFIX_BITS, SUPERVISOR_TABS_MAX_ROWS
        if v10_wire or v11_wire or delta_pids:
            route_table += SUPERVISOR_V10_ROUTES
            require(len(set(route_table)) == len(route_table) == 67, "The installed action receipt was ambiguous.")
            group_bits, max_rows = SUPERVISOR_V10_PID_PREFIX_BITS, SUPERVISOR_V10_MAX_ROWS
        if v11_wire or delta_pids:
            route_table += SUPERVISOR_V11_ROUTES
            require(len(set(route_table)) == len(route_table) == 73, "The installed action receipt was ambiguous.")
            group_bits, max_rows = 0, SUPERVISOR_V11_MAX_ROWS
        route_bits, min_rows = 7, 1
        row_bits = SUPERVISOR_ROW_BITS + 1 - group_bits
        if delta_pids:
            route_table += SUPERVISOR_V12_ROUTES
            require(len(set(route_table)) == len(route_table) == 85, "The installed action receipt was ambiguous.")
            max_rows, row_bits = SUPERVISOR_V12_MAX_ROWS, 122 + route_bits
            if v13_wire:
                min_rows, max_rows = SUPERVISOR_V13_MIN_ROWS, SUPERVISOR_V13_MAX_ROWS
    else:
        route_table = SUPERVISOR_ROUTES
        route_bits, group_bits = 6, SUPERVISOR_PID_PREFIX_BITS if compact_pids else 0
        row_bits = SUPERVISOR_COMPACT_ROW_BITS if compact_pids else SUPERVISOR_ROW_BITS
        min_rows = SUPERVISOR_MAX_ROWS if compact_pids else 0
        max_rows = SUPERVISOR_COMPACT_MAX_ROWS if compact_pids else SUPERVISOR_MAX_ROWS
    prefix_bits = 2 * group_bits
    route_space = 1 << route_bits
    mask = (1 << row_bits) - 1
    prefix_mask = (1 << group_bits) - 1
    coordinator = ("tools/call", "relai_compose:default")
    compose_route = route_table.index(coordinator) if (group_bits or v11_wire) and coordinator in route_table else -1
    pid_mask = (1 << 31) - 1
    delta_bases = ()
    if decoding:
        count = int(header[2])
        require(min_rows <= count <= max_rows, "Malformed supervisor frame sequence.")
        if not v11_wire and not delta_pids:
            bits = prefix_bits + count * row_bits
            size = (bits + 7) // 8
            require(len(frames) == header.end() + (size * 5 + 3) // 4,
                    "Malformed supervisor frame sequence.")
        payload = frames[header.end():]
        if v13_wire:
            raw = supervisor_base93_decode(payload)
        else:
            try:
                raw = base64.b85decode(payload.encode("ascii"))
            except ValueError as error:
                raise RuntimeError("Invalid supervisor frame encoding.") from error
        packed = int.from_bytes(raw, "big")
        if v11_wire:
            require(len(raw) * 8 >= SUPERVISOR_V11_HEADER_BITS, "Malformed supervisor frame sequence.")
            layout = packed >> (len(raw) * 8 - SUPERVISOR_V11_HEADER_BITS)
            delta_width = layout >> 62
            delta_bases = ((layout >> 31) & pid_mask, layout & pid_mask)
            row_bits = 122 + route_bits + delta_width
            mask = (1 << row_bits) - 1
            bits = SUPERVISOR_V11_HEADER_BITS + count * row_bits
            size = (bits + 7) // 8
            require(len(frames) == header.end() + (size * 5 + 3) // 4, "Malformed supervisor frame sequence.")
        if delta_pids:
            decoded_pids, width = read_supervisor_pid_deltas(packed, len(raw) * 8, count, row_bits, v13_wire=v13_wire)
            bits = width + count * row_bits
            size = (bits + 7) // 8
        # A partial terminal group can admit more than one spelling.
        canonical = supervisor_base93_encode(raw) if v13_wire else base64.b85encode(raw).decode("ascii")
        require(len(raw) == size and canonical == payload, "Noncanonical supervisor frame sequence.")
        padding = size * 8 - bits
        require((packed & ((1 << padding) - 1)) == 0, "Noncanonical supervisor frame padding.")
        packed >>= padding
        prefixes = packed >> (count * row_bits)
        frames = []
        for i in reversed(range(count)):
            row_value = (packed >> (i * row_bits)) & mask
            shift = 0 if (row_value & (route_space - 1)) == compose_route else group_bits
            prefix = (prefixes >> shift) & prefix_mask
            identity, route = divmod((prefix << row_bits) | row_value, route_space)
            if v11_wire:
                delta_pid, uuid_prefix = divmod(identity, 1 << 122)
                full_pid = delta_bases[int(route == compose_route)] + delta_pid
                require(1 <= full_pid <= pid_mask, "Malformed dispatch PID.")
                identity = (full_pid << 122) | uuid_prefix
            if delta_pids:
                identity |= decoded_pids[len(frames)] << 122
            high = (identity >> tail) << 2 | 0b10
            identity = (high << tail) | (identity & tail_mask)
            # Keep the original field slices with leading PID/route zeros.
            frames.append(f"{identity:039x}{route:02x}")
    require(isinstance(frames, list) and min_rows <= len(frames) <= max_rows,
            "The installed action receipt was ambiguous.")
    mapped, pids, ids = [], set(), set()
    saw_tabs = saw_v10 = saw_v11 = saw_v12 = False
    for row in frames:
        if decoding:
            pid = int(row[:8], 16)
            compact = row[8:20] + "4" + row[20:39]
            route = int(row[39:], 16)
        else:
            require(isinstance(row, list) and len(row) == 4, "Malformed installed dispatch frame.")
            pid, method, correlation, key = row
            require(isinstance(correlation, str), "Malformed dispatch correlation.")
            compact = correlation.replace("-", "")
        require(type(pid) is int and 1 <= pid <= 2147483647, "Malformed dispatch PID.")
        match = SUPERVISOR_UUID.fullmatch(compact)
        require(match is not None, "Malformed dispatch correlation.")
        canonical = "-".join(match.groups())
        require(pid not in pids and canonical not in ids, "Duplicate supervisor dispatch identity.")
        pids.add(pid)
        ids.add(canonical)
        if decoding:
            require(route < len(route_table), "Unknown installed dispatch route ordinal.")
            method, key = route_table[route]
            mapped.append([pid, method, canonical, key])
        else:
            require(correlation == canonical, "Noncanonical dispatch correlation.")
            require(isinstance(method, str) and isinstance(key, str) and (method, key) in route_table,
                    "Unknown installed dispatch method/binding pair.")
            route = route_table.index((method, key))
            mapped.append(f"{pid:08x}{compact[:12]}{compact[13:]}{route:02x}")
        saw_tabs |= (method, key) == SUPERVISOR_TABS
        saw_v10 |= (method, key) in SUPERVISOR_V10_ROUTES
        saw_v11 |= (method, key) in SUPERVISOR_V11_ROUTES
        saw_v12 |= (method, key) in SUPERVISOR_V12_ROUTES
    require(not delta_pids or saw_v12, "Noncanonical supervisor frame sequence without a V12 method/binding pair.")
    require(not v11_wire or saw_v11, "Noncanonical supervisor frame sequence without a V11 method/binding pair.")
    require(not tabs_wire or saw_tabs, "Noncanonical supervisor frame sequence without Browser Tabs.")
    require(not v10_wire or saw_v10, "Noncanonical supervisor frame sequence without a V10 method/binding pair.")
    if decoding:
        if v11_wire:
            require(supervisor_pid_layout((row[0], row[3] == coordinator[1]) for row in mapped)
                    == (delta_bases, delta_width), "Noncanonical supervisor PID layout.")
        return {**receipt, "read_frames": mapped}
    prefixes = [None, None]
    packed = 0
    if v11_wire:
        delta_bases, delta_width = supervisor_pid_layout(
            (int(row[:8], 16), int(row[39:], 16) == compose_route) for row in mapped)
        row_bits = 122 + route_bits + delta_width
        mask = (1 << row_bits) - 1
        prefix_bits = SUPERVISOR_V11_HEADER_BITS
    if delta_pids:
        packed, prefix_bits = supervisor_pid_deltas(mapped, v13_wire=v13_wire)
    for row in mapped:
        identity = int(row[:39], 16)
        reduced = ((identity >> (tail + 2)) << tail) | (identity & tail_mask)
        route = int(row[39:], 16)
        group = int(route == compose_route)
        if v11_wire:
            reduced -= delta_bases[group] << 122
        if delta_pids:
            reduced &= (1 << 122) - 1
        row_value = (reduced << route_bits) | route
        prefix = row_value >> row_bits
        require(prefixes[group] in (None, prefix), "The final supervisor receipt exceeded its proof bound.")
        prefixes[group] = prefix
        packed = (packed << row_bits) | (row_value & mask)
    if v11_wire:
        layout = (delta_width << 62) | (delta_bases[0] << 31) | delta_bases[1]
        packed |= layout << (len(mapped) * row_bits)
    if group_bits:
        prefix = ((prefixes[0] or 0) << group_bits) | (prefixes[1] or 0)
        packed |= prefix << (len(mapped) * row_bits)
    bits = prefix_bits + len(mapped) * row_bits
    size = (bits + 7) // 8
    raw = (packed << (size * 8 - bits)).to_bytes(size, "big")
    encoded = supervisor_base93_encode(raw) if v13_wire else base64.b85encode(raw).decode("ascii")
    version = 13 if v13_wire else 12 if v12_wire else 11 if v11_wire else 10 if v10_wire else 9 if tabs_wire else 8 if compact_pids else 7
    return {**receipt, "read_frames": f"v{version}:{len(mapped):03d}:" + encoded}


# Keep the six-position b,c,d,e,f,r envelope unless replacing d,r with
# one quoted Base85 pair is strictly shorter. The frame token stays at index four.
SUPERVISOR_FIELDS = ("rust_bootstraps", "code", "drain_ms", "exited_at", "read_frames", "reaped")


def encode_supervisor_receipt(receipt):
    require(isinstance(receipt, dict) and receipt.keys() == set(SUPERVISOR_FIELDS)
            and len(set(SUPERVISOR_FIELDS)) == len(SUPERVISOR_FIELDS)
            and type(receipt["code"]) is int
            and type(receipt["exited_at"]) is float and math.isfinite(receipt["exited_at"])
            and all(type(receipt[name]) is int and receipt[name] >= 0
                    for name in ("reaped", "drain_ms", "rust_bootstraps")),
            "Malformed final supervisor receipt.")
    encoded = [receipt[name] for name in SUPERVISOR_FIELDS]
    # Two unsigned big-endian halves at the smallest common byte width.
    # Count the quotes versus the removed comma; ties keep decimal counters.
    drain, reaped = receipt["drain_ms"], receipt["reaped"]
    width = max(1, (max(drain, reaped).bit_length() + 7) // 8)
    if 2 + (5 * width + 1) // 2 < len(str(drain)) + 1 + len(str(reaped)):
        pair = drain.to_bytes(width, "big") + reaped.to_bytes(width, "big")
        encoded[2] = base64.b85encode(pair).decode("ascii")
        encoded.pop()
    frames = receipt["read_frames"]
    count = len(frames) if isinstance(frames, list) else 0
    v12_wire = isinstance(frames, list) and any(isinstance(row, list) and len(row) == 4
        and (row[1], row[3]) in SUPERVISOR_V12_ROUTES for row in frames)
    v11_wire = not v12_wire and isinstance(frames, list) and any(isinstance(row, list) and len(row) == 4
        and (row[1], row[3]) in SUPERVISOR_V11_ROUTES for row in frames)
    v10_wire = not v12_wire and not v11_wire and isinstance(frames, list) and any(isinstance(row, list) and len(row) == 4
        and (row[1], row[3]) in SUPERVISOR_V10_ROUTES for row in frames)
    tabs_wire = not v12_wire and not v11_wire and not v10_wire and isinstance(frames, list) and any(isinstance(row, list) and len(row) == 4
        and (row[1], row[3]) == SUPERVISOR_TABS for row in frames)
    if v12_wire:
        # Keep byte-identical historical V12 unless its actual representation
        # does not fit; the outer canonical re-encode rejects a V13 alias.
        require(count <= SUPERVISOR_V13_MAX_ROWS, "The installed action receipt was ambiguous.")
        for dense in (False, True):
            if (not dense and count > SUPERVISOR_V12_MAX_ROWS) or (dense and count < SUPERVISOR_V13_MIN_ROWS):
                continue
            encoded[4] = supervisor_binding_codec(
                receipt, decoding=False, v12_wire=not dense, v13_wire=dense)["read_frames"]
            line = json.dumps(encoded, sort_keys=True, ensure_ascii=True, allow_nan=False, separators=(",", ":")) + "\n"
            if len(line) <= SUPERVISOR_RECEIPT_LIMIT:
                return line
        raise RuntimeError("The final supervisor receipt exceeded its proof bound.")
    if tabs_wire or v10_wire or v11_wire:
        encoded[4] = supervisor_binding_codec(receipt, decoding=False, tabs_wire=tabs_wire,
                                              v10_wire=v10_wire, v11_wire=v11_wire)["read_frames"]
        line = json.dumps(encoded, sort_keys=True, ensure_ascii=True, allow_nan=False, separators=(",", ":")) + "\n"
        require(len(line) <= SUPERVISOR_RECEIPT_LIMIT, "The final supervisor receipt exceeded its proof bound.")
        return line
    for compact in (False, True):
        if (not compact and count > SUPERVISOR_MAX_ROWS) or (compact and count < SUPERVISOR_MAX_ROWS):
            continue
        encoded[4] = supervisor_binding_codec(receipt, decoding=False, compact_pids=compact)["read_frames"]
        line = json.dumps(encoded, sort_keys=True, ensure_ascii=True, allow_nan=False, separators=(",", ":")) + "\n"
        if len(line) <= SUPERVISOR_RECEIPT_LIMIT:
            return line
    raise RuntimeError("The final supervisor receipt exceeded its proof bound.")


def read_supervisor_receipt(stream):
    # The installed supervisor pipe is binary. Universal-newline translation
    # would turn a malformed CRLF (possibly byte 4097) into an accepted LF.
    line = stream.read(SUPERVISOR_RECEIPT_LIMIT + 1)
    require(len(line) <= SUPERVISOR_RECEIPT_LIMIT and line.isascii(),
            "Expected one complete bounded supervisor receipt at EOF.")
    if isinstance(line, bytes):
        line = line.decode("ascii")
    require(line.endswith("\n") and line.count("\n") == 1 and "\r" not in line,
            "Expected one complete bounded supervisor receipt at EOF.")
    wire = json.loads(line)
    if type(wire) is list and len(wire) == 5 and type(wire[2]) is str and wire[2].isascii():
        try:
            pair = base64.b85decode(wire[2])
        except ValueError as error:
            raise RuntimeError("Invalid supervisor counter pair.") from error
        require(pair and len(pair) % 2 == 0, "Malformed supervisor counter pair.")
        width = len(pair) // 2
        wire[2] = int.from_bytes(pair[:width], "big")
        wire.append(int.from_bytes(pair[width:], "big"))
    require(type(wire) is list and len(wire) == len(SUPERVISOR_FIELDS),
            "Malformed final supervisor receipt envelope.")
    full = dict(zip(SUPERVISOR_FIELDS, wire))
    receipt = supervisor_binding_codec(full, decoding=True)
    # This also rejects Base85 aliases, shared leading zeros and a longer form.
    require(encode_supervisor_receipt(receipt) == line,
            "The final supervisor receipt was not a canonical envelope.")
    return receipt


def ui_start_interrupted_stage(payload):
    if len(payload) > READ_LOG_LIMIT:
        return None
    marker = b"RELAI_DEB_UI_START_INTERRUPTED="
    lines = [line[len(marker):] for line in payload.splitlines(keepends=True) if line.startswith(marker)]
    stages = ("admitted", "launch-entered", "launch-resolved", "context-created", "routes-ready", "page-created",
              "navigation-entered", "navigation-resolved")
    if len(lines) != 1:
        return "unverified" if lines else None
    for index, stage in enumerate(stages):
        if lines[0] == b"01234567"[:index + 1] + b"\n":
            return stage
    return "unverified"


def supervise_owned_desktop():
    require_disposable_ci()
    become_subreaper()
    # The receipt channel belongs to the supervisor, not the application.
    with tempfile.TemporaryFile() as log:
        process = subprocess.Popen([BINARY], stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        _, start_ticks = process_identity(process.pid)
        print(json.dumps({"pid": process.pid, "start_ticks": start_ticks}), flush=True)
        exit_code, during_run = wait_owned_desktop(process, timeout=115)
        exited_at = time.monotonic()
        reaped, drain_ms = drain_adopted_children(DRAIN_TIMEOUT_S)
        log.seek(0)
        owner_marker = b"[relai-desktop] pristine local setup committed by Rust"
        payload = log.read(READ_LOG_LIMIT + 1)
        bootstrap_count = payload[:64 * 1024].splitlines().count(owner_marker)
        frames = None
        if RELEASE_INPUT and os.environ.get("REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH") == "1":
            stage = ui_start_interrupted_stage(payload)
            if stage is not None:
                print(f"RELAI_INSTALLED_DEB_UI_START_LAST_PHASE={stage}", file=sys.stderr, flush=True)
            frames = private_read_dispatches(payload)
    print(encode_supervisor_receipt({
        "code": exit_code, "exited_at": exited_at, "reaped": during_run + reaped,
        "drain_ms": drain_ms, "rust_bootstraps": bootstrap_count, "read_frames": frames,
    }), end="", flush=True)


def require_service_port_closed():
    with socket.socket() as probe:
        probe.settimeout(1)
        require(probe.connect_ex((LOOPBACK, SERVICE_PORT)) == errno.ECONNREFUSED,
                "The fixed local service port was not closed.")


UI_PROOF_HTTP_PROBES = {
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


def ui_proof_http_probe(method, route, payload, ui_proof):
    if ui_proof is not True or method != "POST" or route != "/mcp" or payload is None:
        return None
    probe = payload.get("id")
    action = UI_PROOF_HTTP_PROBES.get(probe) if type(probe) is int else None
    params = payload.get("params")
    args = params.get("arguments") if isinstance(params, dict) else None
    if (action is not None and payload.get("method") == "tools/call"
            and isinstance(params, dict) and params.get("name") == "relai_ui"
            and isinstance(args, dict) and args.get("action") == action):
        return probe
    return None


def local_service_request(method, route, *, token=None, payload=None, ui_proof=False, ui_start_timeout=None,
                          ui_start_launch=None, browser_start_launch=None, local_port=SERVICE_PORT):
    headers = {"Accept": "application/json, text/event-stream"}
    if token is not None:
        headers["Authorization"] = f"Bearer {token}"
    content = None
    if payload is not None:
        headers.update({"Content-Type": "application/json", "MCP-Method": payload["method"],
                        "MCP-Protocol-Version": "2026-07-28"})
        if payload["method"] in ("tools/call", "resources/read"):
            field = "name" if payload["method"] == "tools/call" else "uri"
            headers["MCP-Name"] = payload["params"][field]
        content = json.dumps(payload).encode()
    ui_probe = ui_proof_http_probe(method, route, payload, ui_proof)
    launch_observer = ui_probe == 521 and token is not None and ui_start_launch is not None
    if launch_observer:
        require(re.fullmatch(r"[a-f0-9]{32}", ui_start_launch["nonce"]) is not None, "Invalid UI fixture challenge.")
        headers[UI_START_LAUNCH_NONCE] = ui_start_launch["nonce"]
        ui_start_launch["digest"] = None
    # Cold #521 alone gets a fixture socket budget: the installed stdio
    # 40s no-reply allowance less the existing 15s desktop close reserve.
    # This is not the Playwright deadline or the npm HTTP client policy.
    # Persistent #700 and the independent Close Tab setup #644 are fresh
    # headed launches, both with the existing cold-start allowance. #701 is reuse.
    tabs_start = (method == "POST" and route == "/mcp" and token is not None
                  and (payload or {}).get("id") in (700, 644) and payload.get("method") == "tools/call"
                  and payload.get("params", {}).get("name") == "relai_browser"
                  and payload["params"].get("arguments", {}).get("action") == "start")
    browser_observer = tabs_start and payload.get("id") == 644 and browser_start_launch is not None
    if browser_observer:
        args = payload["params"]["arguments"]
        require(set(args) == {"action", "workspace", "work_id", "profile", "url"}
                and args["workspace"] == PROJECT_ALIAS and args["profile"] == "ephemeral"
                and isinstance(args["work_id"], str) and args["work_id"]
                and re.fullmatch(r"http://127\.0\.0\.1:[1-9][0-9]{0,4}/first", args["url"])
                and re.fullmatch(r"[a-f0-9]{32}", browser_start_launch["nonce"]),
                "Invalid disposable Browser launch challenge.")
        headers[BROWSER_START_LAUNCH_NONCE] = browser_start_launch["nonce"]
        browser_start_launch["digest"] = None
    connection = HTTPConnection(LOOPBACK, local_port, timeout=25 if ui_probe == 521 or tabs_start else 5)
    phase = "send-request"
    try:
        connection.request(method, route, body=content, headers=headers)
        phase = "response-headers"
        response = connection.getresponse()
        phase = "response-body"
        body = response.read(262145)
        require(len(body) <= 262144, "Unexpected oversized response from local fixture.")
        if launch_observer or browser_observer:
            launch = browser_start_launch if browser_observer else ui_start_launch
            witness = response.headers.get_all(BROWSER_START_LAUNCH_HEADER if browser_observer else UI_START_LAUNCH_HEADER, [])
            if len(witness) == 1 and re.fullmatch(r"[a-f0-9]{64}", witness[0]):
                launch["digest"] = witness[0]
        return response.status, body
    except TimeoutError:
        if ui_probe == 521 and ui_start_timeout is not None:
            # Sample before closing the socket can cancel the original call
            # and reap the browser. A diagnostic must not replace the timeout.
            try:
                ui_start_timeout()
            except (OSError, RuntimeError, ValueError):
                pass
        if ui_probe is not None:
            raise TimeoutError(f"Installed UI fixture #{ui_probe} timed out (phase={phase}).") from None
        raise
    finally:
        connection.close()


def iter_direct_children(pid):
    # /proc/<pid>/task/<tid>/children is per thread; an owned child can have
    # been spawned by any of the desktop/service threads.
    for task in Path(f"/proc/{pid}/task").iterdir():
        try:
            children = (task / "children").read_text().split()
        except FileNotFoundError:
            continue  # A parent thread may have exited mid-snapshot.
        yield from children


def direct_children(pid):
    return set(iter_direct_children(pid))


def prove_owned_http_service(pid, token):
    require(SERVICE_NODE.is_file() and SERVICE_ENTRY.is_file(),
            "Installed package is missing the local service or its pinned runtime.")
    owned_nodes = []
    for child in direct_children(pid):
        require(child.isdecimal(), "Invalid child identity in the app process record.")
        proc = Path("/proc") / child
        try:
            if (proc / "exe").resolve(strict=True) != SERVICE_NODE.resolve(strict=True):
                continue
            argv = (proc / "cmdline").read_bytes().rstrip(b"\0").split(b"\0")
            require(len(argv) >= 2 and argv[1] == os.fsencode(SERVICE_ENTRY),
                    "The bundled runtime launched a different service entry.")
            if RELEASE_INPUT:
                require(argv[1:] == [os.fsencode(SERVICE_ENTRY), b"--host", b"127.0.0.1", b"--no-profile-write"],
                        "The ordinary Debian supervisor changed its native-owned no-profile-write launch.")
            require(process_identity(int(child))[0] == pid,
                    "The installed desktop does not own the bundled service process.")
            owned_nodes.append(child)
        except FileNotFoundError:
            continue  # A transient non-service child may already have exited.
    require(len(owned_nodes) == 1, "The installed desktop did not start exactly one bundled service.")

    prove_local_service_access(token)
    if RELEASE_INPUT:
        prove_standalone_dashboard_admission(token)
    print("RELAI_INSTALLED_DEB_NATIVE_SERVICE=owned-bundled-node bearer-required mcp-discover", flush=True)
    return int(owned_nodes[0])


def prove_standalone_dashboard_admission(token):
    # The browser dashboard on the app-owned standalone service still uses
    # its private throwaway token and session cookie. The desktop unlocks
    # neither through this endpoint nor through a retired Electron code.
    def open_dashboard(query=None, cookie=None):
        path = "/dashboard" + ("?" + urlencode(query) if query else "")
        with closing(HTTPConnection(LOOPBACK, SERVICE_PORT, timeout=5)) as connection:
            connection.request("GET", path, headers={"Cookie": cookie} if cookie else {})
            response = connection.getresponse()
            body = response.read(65537)
            require(len(body) <= 65536, "The standalone dashboard reply exceeded its fixture budget.")
            return response.status, response.headers.get_all("Set-Cookie", []), body

    for query in (None, {"bootstrap": "retired-fixture", "token": token}):
        code, cookies, _ = open_dashboard(query)
        require(code == 401 and not cookies,
                "The standalone dashboard accepted unauthenticated or retired Electron admission.")
    code, cookies, body = open_dashboard({"token": token})
    require(code == 200 and len(cookies) == 1 and b'id="dashboardRoot"' in body
            and re.fullmatch(r"relai_dashboard_session=[A-Za-z0-9_-]{43}; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200", cookies[0]),
            "The standalone dashboard did not issue its expected browser session.")
    code, _, body = open_dashboard(cookie=cookies[0].split(";", 1)[0])
    require(code == 200 and b'id="dashboardRoot"' in body,
            "The standalone dashboard did not reopen with its browser session.")
    print("RELAI_INSTALLED_DEB_DASHBOARD_ADMISSION=browser-cookie-preserved electron-bootstrap-denied", flush=True)


def prove_local_service_access(token, *, local_port=SERVICE_PORT):
    status, body = local_service_request("GET", "/health", local_port=local_port)
    require(status == 200 and json.loads(body).get("auth") == "bearer",
            "The app-owned service did not report bearer-authenticated mode.")
    discovery = {"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {"_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "native-installed-fixture", "version": "1.0.0"},
        "io.modelcontextprotocol/clientCapabilities": {},
    }}}
    denied, _ = local_service_request("POST", "/mcp", payload=discovery, local_port=local_port)
    require(denied == 401, "The installed service allowed a request without the saved bearer.")
    admitted, body = local_service_request("POST", "/mcp", token=token, payload=discovery, local_port=local_port)
    if not body.startswith(b"{"):
        data = [line[5:].strip() for line in body.splitlines() if line.startswith(b"data:")]
        require(len(data) == 1, "Expected one MCP discovery response.")
        body = data[0]
    result = json.loads(body)
    require(admitted == 200 and result.get("id") == 1 and
            "tools" in result.get("result", {}).get("capabilities", {}),
            "The installed service did not complete authorized MCP discovery.")


def declared_deb_read_owner(declaration, receipt):
    """Check package selection only; these bytes are not runtime dispatch proof."""
    roles = {
        b"export const INSTALLED_READ_OWNER = 'unselected';\n": False,
        b"export const INSTALLED_READ_OWNER = 'linux-x64-deb-rust';\n": True,
    }
    require(declaration in roles, "The release DEB has an invalid Read ownership declaration.")
    record = json.loads(receipt)
    require(isinstance(record, dict) and record.get("schemaVersion") == 1
            and record.get("packageIdentity") == "com.relai.mcp"
            and record.get("platform") == "linux" and record.get("arch") == "x64"
            and isinstance(record.get("files"), list),
            "The release DEB Read declaration has no matching service receipt.")
    entries = [entry for entry in record["files"] if isinstance(entry, dict)
               and entry.get("path") == "src/mcp/installedReadOwnership.js"]
    require(len(entries) == 1 and entries[0].get("bytes") == len(declaration)
            and entries[0].get("sha256") == hashlib.sha256(declaration).hexdigest()
            and entries[0].get("executable") is False,
            "The release DEB Read declaration differs from its service receipt.")
    return roles[declaration]


def require_deb_read_selection(declared, observed):
    require(observed in (b"true", b"false"),
            "The installed canonical Read selector could not be determined.")
    require((observed == b"true") == declared,
            "The installed Read selector does not honor the exact release DEB declaration.")
    return declared


def selected_deb_read_owner(home, archive_extract):
    if not RELEASE_INPUT:
        return None
    # Ask the actual installed selector, not the presence of a Rust file or an
    # environment flag. The bundled Node only imports the selector in a fresh
    # empty profile; it never starts a server or exercises the action itself.
    module = SERVICE_ROOT / "src/mcp/installedRustActions.ts"
    # The existing release-input job has already independently opened the
    # archive here for its Config Doctor proof. Require its exact selector too.
    inspected = archive_extract
    archive_module = inspected / module.relative_to("/")
    require(module.is_file() and not module.is_symlink() and module.stat().st_uid == 0
            and not module.stat().st_mode & 0o022 and archive_module.is_file()
            and not archive_module.is_symlink() and digest(module) == digest(archive_module),
            "The installed Read selector differs from the exact release archive.")
    # Both fresh and saved-profile upgrade gates use this same check. A
    # selected package must not quietly skip the app-owned HTTP/child proof
    # when a broken selector returns false. Compare the actual declaration
    # and its seal to the independently extracted release archive first.
    package_bytes = []
    for relative in ("src/mcp/installedReadOwnership.js", "relai-service-runtime.json"):
        artifact = SERVICE_ROOT / relative
        archive_artifact = inspected / artifact.relative_to("/")
        info = artifact.lstat()
        require(artifact.is_file() and not artifact.is_symlink() and info.st_uid == 0
                and info.st_nlink == 1 and not info.st_mode & 0o133
                and archive_artifact.is_file() and not archive_artifact.is_symlink(),
                "The installed Read declaration or service receipt is outside the package seal.")
        data = artifact.read_bytes()
        require(data == archive_artifact.read_bytes(),
                "The installed Read declaration or service receipt differs from the exact release archive.")
        package_bytes.append(data)
    declared = declared_deb_read_owner(*package_bytes)
    packager = runpy.run_path(str(Path(__file__).with_name("package-native-desktop-linux.py")))
    archive_resources = inspected / SERVICE_ROOT.relative_to("/")
    verify_no_electron = packager["verify_released_desktop_bridges_absent"]
    verify_no_electron(archive_resources)
    verify_no_electron(SERVICE_ROOT)
    for resources in (archive_resources, SERVICE_ROOT):
        packager["verify_released_build_identity"](resources)
    verify_windows_uia = packager["verify_released_windows_uia_payload"]
    verify_windows_uia(archive_resources)
    verify_windows_uia(SERVICE_ROOT)
    verify_browser_driver = packager["verify_released_browser_driver_payload"]
    verify_browser_driver(archive_resources)
    verify_browser_driver(SERVICE_ROOT)
    verify_dispatcher = packager["verify_released_desktop_dispatcher"]
    require(verify_dispatcher(SERVICE_ROOT) == verify_dispatcher(archive_resources),
            "The installed desktop dispatcher differs from the exact release archive.")
    if declared:
        verify_http_probe = packager["verify_released_http_probe_payload"]
        verify_http_probe(archive_resources)
        verify_http_probe(SERVICE_ROOT)
        verify_search = packager["verify_released_search_payload"]
        verify_search(archive_resources)
        verify_search(SERVICE_ROOT)
        verify_finite_replay = packager["verify_released_finite_replay_absence"]
        verify_finite_replay(archive_resources)
        verify_finite_replay(SERVICE_ROOT)
        verify_process_read = packager["verify_released_process_read_payload"]
        verify_process_read(archive_resources)
        verify_process_read(SERVICE_ROOT)
    probe = home / "read-selector"
    probe.mkdir(mode=0o700)
    selected = subprocess.run([
        SERVICE_NODE, "--no-warnings", "--input-type=module", "-e",
        "import {isInstalledRustBinding} from './src/mcp/installedRustActions.ts';"
        "process.stdout.write(String(isInstalledRustBinding('relai_read')));",
    ], cwd=SERVICE_ROOT, env={"HOME": str(probe), "TMPDIR": str(probe), "LC_ALL": "C.UTF-8"},
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        timeout=15, check=True)
    if not require_deb_read_selection(declared, selected.stdout):
        return None

    verify_changes = packager["verify_released_changes_payload"]
    verify_changes(archive_resources)
    verify_changes(SERVICE_ROOT)

    # Both hosted release-input lifecycles exercise Displays below with this
    # same service. Require the retired Node probe to be absent from the exact
    # archive and from the app-owned service's installed modules.
    verify_displays = packager["verify_released_computer_displays_payload"]
    verify_displays(archive_resources)
    verify_displays(SERVICE_ROOT)
    verify_uri = packager["verify_released_desktop_open_uri_payload"]
    verify_uri(archive_resources)
    verify_uri(SERVICE_ROOT)
    verify_reveal = packager["verify_released_desktop_reveal_payload"]
    verify_reveal(archive_resources)
    verify_reveal(SERVICE_ROOT)
    verify_open_path = packager["verify_released_desktop_open_path_payload"]
    verify_open_path(archive_resources)
    verify_open_path(SERVICE_ROOT)
    verify_application = packager["verify_released_desktop_application_payload"]
    verify_application(archive_resources)
    verify_application(SERVICE_ROOT)

    binary = SERVICE_ROOT.parent / "relai-mcp"
    manifest = binary.with_name("installed-actions.json")
    for artifact in (binary, manifest):
        info = artifact.lstat()
        require(artifact.is_file() and not artifact.is_symlink() and info.st_uid == 0
                and info.st_nlink == 1 and not info.st_mode & 0o022,
                "The installed canonical Read owner is outside the package seal.")
    # This is the same exact .deb extraction already used by the hosted
    # release-input install step, not a candidate binary or a lookup on PATH.
    expected = inspected / binary.relative_to("/")
    archive_manifest = expected.with_name(manifest.name)
    require(all(item.is_file() and not item.is_symlink() for item in (expected, archive_manifest)),
            "The release archive did not carry regular owner files.")
    pin = binary.stat()
    sha256 = digest(expected)
    require(0 < pin.st_size <= 32 * 1024 * 1024 and pin.st_mode & 0o111
            and pin.st_size == expected.stat().st_size and digest(binary) == sha256
            and archive_manifest.read_bytes() == manifest.read_bytes()
            and json.loads(manifest.read_bytes()) == {
                "schemaVersion": 1, "platform": "linux", "arch": "x64", "binary": "relai-mcp",
                "protocol": 2, "sha256": sha256, "size": pin.st_size,
            }, "The installed canonical Read owner differs from the exact release archive.")
    return pin, sha256


def preexisting_action_children(node_pid):
    # Snapshot the direct children before sending a serialized action. A
    # pre-existing child cannot witness a new effect, even with the exact
    # executable. Identity includes its start tick, not just its PID.
    prior = set()
    for child in direct_children(node_pid):
        require(child.isdecimal(), "Invalid service child identity.")
        pid = int(child)
        try:
            parent, started = process_identity(pid)
            if parent == node_pid:
                prior.add((pid, started))
        except (FileNotFoundError, ProcessLookupError):
            continue
    return prior


@contextmanager
def hold_fixture_probe_lease(path, expected):
    # Linux x64 f_owner_ex: send SIGIO only to this observer thread.
    # No process-global signal handler, privilege, pause signal, or app hook.
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK)
    io = {signal.SIGIO}
    previous = signal.pthread_sigmask(signal.SIG_BLOCK, io)
    leased = False
    try:
        info = os.fstat(fd)
        current = path.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.geteuid()
                and (info.st_dev, info.st_ino) == (current.st_dev, current.st_ino)
                and info.st_size == len(expected) and os.read(fd, len(expected) + 1) == expected,
                "The observation lease requires the exact owned fixture file.")
        require(not (io & (previous | signal.sigpending())),
                "The observer could not exclusively receive its Linux lease notification.")
        try:
            fcntl.fcntl(fd, 15, struct.pack("=ii", 0, get_native_id()))  # F_SETOWN_EX, F_OWNER_TID
            fcntl.fcntl(fd, fcntl.F_SETLEASE, fcntl.F_WRLCK)
            leased = True
        except OSError:
            raise RuntimeError("Could not acquire the bounded synthetic fixture observation lease.") from None
        yield fd
    finally:
        try:
            # This also releases a breaking write lease when the request
            # fails or the witness is wrong, before joining its HTTP thread.
            os.close(fd)
        finally:
            try:
                if leased:
                    signal.sigtimedwait(io, 0)
            finally:
                signal.pthread_sigmask(signal.SIG_SETMASK, previous)


def request_with_action_observation(send, observe, observed, *, expected_owners, diagnostic_units=None,
                                    fixture_lease=None, definition_running=None, unit_count=1):
    definition_work, definition_deadline = definition_running or (None, None)
    require(definition_running is None or (expected_owners == 1 and diagnostic_units is None and fixture_lease is None
            and isinstance(definition_work, str) and bool(definition_work) and definition_deadline is not None),
            "Invalid running Definition witness assignment.")
    armed = Event()

    def request():
        armed.wait()
        return send()

    with ThreadPoolExecutor(max_workers=1) as pool:
        if fixture_lease is not None:
            probe, path, expected = fixture_lease
            require(probe in (16, 26) and expected_owners == 1 and diagnostic_units is None,
                    "Invalid fixture lease witness assignment.")
            with hold_fixture_probe_lease(path, expected) as fd:
                pending = pool.submit(request)
                armed.set()
                deadline = time.monotonic() + 2
                broken = False
                # #26's real queued Exec can acknowledge running before
                # cat opens the file. Keep waiting for the kernel break and
                # the independent live owner, never infer either from HTTP.
                while (probe == 26 or not pending.done()) and time.monotonic() < deadline:
                    if not broken:
                        event = signal.sigtimedwait({signal.SIGIO}, max(0, min(0.02, deadline - time.monotonic())))
                        broken = (event is not None and fcntl.fcntl(fd, fcntl.F_GETLEASE) == fcntl.F_RDLCK)
                    if broken:
                        observe()
                        if observed:
                            break
                        time.sleep(0.0005)
                joined = broken and list(observed.values()) == [True]
            # No acquisition retry. The installed response and the private
            # receipt still must independently match this exact exec and PID.
            if not joined:
                shape = action_child_reply_shape(*pending.result(), probe)
                raise RuntimeError(f"Fixture #{probe} could not confirm its blocked pinned child (response={shape}).")
        else:
            pending = pool.submit(request)
        # Any short installed action (including retained Result) can finish
        # inside one ordinary polling sleep. Front-load live sampling for
        # at most 100ms. A Compose coordinator or a separate validation unit
        # does not end the burst before its distinct counterpart is seen.
        rapid_until = time.monotonic() + 0.100
        armed.set()
        while not pending.done():
            observe()
            if expected_owners:
                awaiting_child = (len(observed) < expected_owners or
                                  (diagnostic_units is not None and len(diagnostic_units) < unit_count))
            else:
                # A denial cannot count as observed until it finishes
                # without a child; an observed child will fail below.
                awaiting_child = not observed and not diagnostic_units
            if awaiting_child and time.monotonic() < rapid_until:
                os.sched_yield()
            else:
                time.sleep(0.0005)
        result = pending.result()
        # Completion can race the last loop condition. This samples /proc
        # while available and never reconstructs a child from its response.
        observe()
        if (definition_running is not None and not observed
                and action_child_reply_shape(*result, 290, expected_work_id=definition_work) == "tool-running"):
            # This HTTP acknowledgment is not terminal. The single admitted
            # Definition can still launch after grace. Keep observing its
            # original child only within the existing action drain deadline.
            # The handle schedules observation; only /proc can add a witness.
            while not observed and time.monotonic() < definition_deadline:
                observe()
                if not observed:
                    time.sleep(0.0005)
        return result


GIT_WORKTREE_DENIAL_PROBES = frozenset((332, 482))
FIXED_GIT_PROBES = frozenset((330, 331, 338, 339, 480, 481, 485, 486, 487, 488, 489, 490, 496, 497)) | GIT_WORKTREE_DENIAL_PROBES
FIXED_GIT_OBSERVATION_PROBES = frozenset((480, 481))


def hardened_fixed_git_argv(args):
    return (len(args) >= 11 and args[1] == b"-c" and args[2].startswith(b"core.hooksPath=")
            and args[3:11] == [b"-c", b"core.fsmonitor=false", b"-c", b"commit.gpgSign=false",
                               b"-c", b"tag.gpgSign=false", b"-c", b"push.gpgSign=false"])

def executable_witness_stamp(info):
    return (info.st_dev, info.st_ino, info.st_size, info.st_mode, info.st_mtime_ns, info.st_ctime_ns)


class ActionWitnessFiles:
    """Bound live executable custody; never treat a held file as verified."""

    def __init__(self, maximum):
        self.maximum = maximum
        self.files = []

    def capture(self, executable, snapshot, target, key, owner_fds, launch_fd):
        require(len(self.files) < self.maximum, "Action exceeded the bounded live guest witness slots.")
        duplicate = os.dup(executable.fileno())
        try:
            held = os.fdopen(duplicate, "rb")
        except BaseException:
            os.close(duplicate)
            raise
        self.files.append((held, snapshot, target, key, owner_fds, launch_fd))
        target[key] = None  # Scheduling only. The witness assertions require True.

    def verify(self, sha256):
        for held, snapshot, target, key, owner_fds, launch_fd in self.files:
            target[key] = (executable_witness_stamp(os.fstat(held.fileno())) == snapshot
                           and hashlib.file_digest(held, "sha256").hexdigest() == sha256
                           and executable_witness_stamp(os.fstat(held.fileno())) == snapshot)
            if owner_fds is not None and target[key]:
                owner_fds[key] = launch_fd

    def close(self):
        for held, *_ in self.files:
            held.close()
        self.files.clear()


def observe_owned_read_child(node_pid, pin, sha256, observed, *, exec_owner=False, diagnostic_units=None, owner_fds=None,
                             pending_exec=None, prior_children=(), forbidden_direct_git=None, fixed_git_probe=None,
                             witness_files=None):
    expected = [b"--installed-mcp-action", b"authenticated-http"]
    if exec_owner:
        expected.append(b"--exec-stdio")
    # For short Status/Result calls, open each live candidate before
    # reading the next thread's index. Still exhaust every thread; repeated
    # sightings are deduplicated by (PID, start tick), never by PID alone.
    stream_work = witness_files is not None and diagnostic_units is None
    children = iter_direct_children(node_pid) if stream_work else direct_children(node_pid)
    hold_work_identity = stream_work and forbidden_direct_git is None
    for child in children:
        require(child.isdecimal(), "Invalid service child identity.")
        child_pid = int(child)
        proc = Path("/proc") / child
        proc_fd, pidfd = None, None
        try:
            if hold_work_identity:
                # This kernel directory cannot rebind to a recycled PID.
                # Use it for all three live facts: parent/start, argv and exe.
                proc_fd = os.open(proc, os.O_PATH | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
                proc = Path(f"/proc/self/fd/{proc_fd}")
            parent, started = proc_identity(proc) if proc_fd is not None else process_identity(child_pid)
            if (parent != node_pid or (child_pid, started) in observed or (child_pid, started) == pending_exec
                    or (child_pid, started) in prior_children
                    or (diagnostic_units is not None and (child_pid, started) in diagnostic_units)):
                continue
            args = None
            if forbidden_direct_git is not None:
                git_inode = (forbidden_direct_git.st_dev, forbidden_direct_git.st_ino)
                before = (proc / "exe").stat()
                direct_git = (before.st_dev, before.st_ino) == git_inode
                probe = f" Probe #{fixed_git_probe}." if fixed_git_probe in FIXED_GIT_PROBES else ""
                message = ("Observed the system Git executable launched directly by installed Node"
                           " during a fixed Git command turn." + probe)
                if process_identity(child_pid) != (node_pid, started):
                    continue
                if direct_git:
                    require(fixed_git_probe in FIXED_GIT_OBSERVATION_PROBES, message)
                argv_snapshot = (proc / "cmdline").read_bytes()
                args = argv_snapshot.rstrip(b"\0").split(b"\0")
                after = (proc / "exe").stat()
                if process_identity(child_pid) != (node_pid, started):
                    continue
                if (after.st_dev, after.st_ino) == git_inode:
                    require(fixed_git_probe in FIXED_GIT_OBSERVATION_PROBES, message)
                    if not direct_git:
                        # PPID/start survive exec; discard the inherited argv
                        # and read it again after the Git executable is visible.
                        argv_snapshot = (proc / "cmdline").read_bytes()
                        rechecked = (proc / "exe").stat()
                        if process_identity(child_pid) != (node_pid, started):
                            continue
                        require((rechecked.st_dev, rechecked.st_ino) == git_inode,
                                message + " Executable changed while sampled.")
                    # Linux can publish /proc/PID/exe during exec before
                    # the new argument range is readable. Retry only an empty
                    # snapshot, never a complete unexpected command. Pin all
                    # retries to this exact child and system Git executable.
                    for _ in range(24):
                        if argv_snapshot:
                            break
                        os.sched_yield()
                        try:
                            argv_snapshot = (proc / "cmdline").read_bytes()
                            sampled = (proc / "exe").stat()
                            identity = process_identity(child_pid)
                        except (FileNotFoundError, ProcessLookupError):
                            raise RuntimeError(message + " Argument shape: argv-unavailable.") from None
                        require(identity == (node_pid, started)
                                and (sampled.st_dev, sampled.st_ino) == git_inode,
                                message + " Executable or process changed while sampled.")
                    require(argv_snapshot, message + " Argument shape: argv-unavailable.")
                    require(argv_snapshot.endswith(b"\0"), message + " Argument shape: argv-malformed.")
                    args = argv_snapshot[:-1].split(b"\0")
                    hardened = hardened_fixed_git_argv(args)
                    # Commit owns v2 and bounded literal v1. Only the separate
                    # Work integrity reconciliation remains a direct Node v1.
                    status = args[11:] == [b"--no-optional-locks", b"status", b"--porcelain=v1",
                                           b"-z", b"--branch", b"--untracked-files=normal"]
                    shape = ("hardening-mismatch" if not hardened else
                             "non-status" if args[11:13] != [b"--no-optional-locks", b"status"] else
                             "status-version" if args[13:14] != [b"--porcelain=v1"] else
                             "status-scope")
                    require(hardened and status, message + f" Argument shape: {shape}.")
                    continue
                require(not direct_git, message + " Executable changed while sampled.")
            if args is None:
                args = (proc / "cmdline").read_bytes().rstrip(b"\0").split(b"\0")
            if not re.fullmatch(rb"/proc/" + str(node_pid).encode() + rb"/fd/[0-9]+", args[0]):
                continue  # Normal background direct namespace is not a Read-owner receipt.
            if proc_fd is not None:
                # Open pidfd before opening the image from the anchored proc
                # directory. A reused numeric PID cannot supply that image.
                pidfd = os.pidfd_open(child_pid)
            with (proc / "exe").open("rb") as executable:
                info = os.fstat(executable.fileno())
                try:
                    current = proc_identity(proc) if proc_fd is not None else process_identity(child_pid)
                except (FileNotFoundError, ProcessLookupError):
                    if pidfd is None:
                        raise
                    require(not app_is_alive(pidfd), "Short Work process stat disappeared before verified exit.")
                    # An exiting child can lose its proc entries after we
                    # opened the live executable. The held directory already
                    # binds the parent/start and argv to this exact open.
                except OSError:
                    if pidfd is None:
                        raise
                    raise RuntimeError("Short Work process stat could not be read.") from None
                except (IndexError, ValueError):
                    if pidfd is None:
                        raise
                    raise RuntimeError("Short Work process stat was malformed.") from None
                else:
                    if current != (node_pid, started):
                        continue
                # A validation request has two distinct, exact roles. A unit
                # may never satisfy the public interpreter's PID/UUID join.
                target = observed
                expected_argv = expected
                if diagnostic_units is not None and args[1:] == [*expected, b"--exec-stdio"]:
                    target = diagnostic_units
                    expected_argv = [*expected, b"--exec-stdio"]
                matches = ((info.st_dev, info.st_ino, info.st_size, info.st_mode) ==
                           (pin.st_dev, pin.st_ino, pin.st_size, pin.st_mode) and args[1:] == expected_argv)
                key = (child_pid, started)
                if witness_files is not None:
                    require(len(observed) + len(diagnostic_units or ()) < witness_files.maximum,
                            "Action exceeded the bounded live guest witness slots.")
                    if matches:
                        # Both identity and argv were measured live above.
                        # Avoid hashing a large ELF while other short-lived
                        # owned children are still entering and leaving /proc.
                        witness_files.capture(
                            executable, executable_witness_stamp(info), target, key,
                            owner_fds if target is observed else None, args[0])
                        continue
                exact = matches and hashlib.file_digest(executable, "sha256").hexdigest() == sha256
                target[key] = exact
                if owner_fds is not None and target is observed and exact:
                    owner_fds[key] = args[0]
        except (FileNotFoundError, ProcessLookupError):
            continue  # No live executable opened; never infer a spawn.
        finally:
            if pidfd is not None:
                os.close(pidfd)
            if proc_fd is not None:
                os.close(proc_fd)


def action_child_reply_shape(status, response, probe_id, *, expected_work_id=None):
    # A tiny closed diagnostic only. The normal HTTP, framing and body
    # assertions never use this classification as authorization or evidence.
    if status != 200:
        return "non-ok-http"
    if len(response) > 1024 * 1024:
        return "unclassified"
    if not response.startswith(b"{"):
        frames = [row[5:].strip() for row in response.splitlines() if row.startswith(b"data:")]
        if len(frames) != 1:
            return "unclassified"
        response = frames[0]
    try:
        reply = json.loads(response)
    except (ValueError, RecursionError):
        return "unclassified"
    if not isinstance(reply, dict) or reply.get("id") != probe_id:
        return "unclassified"
    if "error" in reply:
        return "rpc-error"
    result = reply.get("result")
    if isinstance(result, dict):
        if result.get("isError") is True:
            return "tool-denied"
        body = result.get("structuredContent")
        if result.get("isError") is False and isinstance(body, dict) and body.get("ok") is True:
            if probe_id == 290 and body.get("status") == "running":
                operation = body.get("operationId")
                return ("tool-running" if reply.get("jsonrpc") == "2.0" and isinstance(operation, str)
                        and re.fullmatch(r"fallback_[A-Za-z0-9_-]{20,160}", operation)
                        and (expected_work_id is None or body.get("work_id") == expected_work_id) else "unclassified")
            return "tool-success"
        contents = result.get("contents")
        if (probe_id == 16 and "isError" not in result and isinstance(contents, list) and len(contents) == 1
                and isinstance(contents[0], dict) and contents[0].get("mimeType") == "application/octet-stream"
                and isinstance(contents[0].get("blob"), str) and isinstance(contents[0].get("uri"), str)):
            return "resource-success"
    return "unclassified"


class MissingWorkStatusChild(RuntimeError):
    def __init__(self, message, probe, prior_pids):
        super().__init__(message)
        self.probe = probe
        self.prior_pids = prior_pids


def require_action_child_witnesses(observed, expected, probe_id, *, status=None, response=b"", prior_status_pids=None):
    witnesses = list(observed.values())
    if witnesses == [True] * expected:
        return
    # Failure evidence only. Never serialize PIDs, start times, executable
    # paths, hashes, arguments, or any part of the public reply.
    if not witnesses:
        shape = "zero"
    elif len(witnesses) > expected:
        shape = "extra" if all(witnesses) else "extra-with-wrong"
    elif not all(witnesses):
        shape = "wrong"
    else:
        shape = "missing"
    probe = probe_id if type(probe_id) is int and 1 <= probe_id <= 9999 else "unknown"
    count = str(len(witnesses)) if len(witnesses) <= 2 else "3+"
    reply_shape = action_child_reply_shape(status, response, probe_id) if status is not None else None
    reply = f", response={reply_shape}" if reply_shape is not None else ""
    message = ("Did not observe exactly the expected pinned native Read child for the actual request."
               f" (probe={probe}, expected={expected}, observed={count}, shape={shape}{reply})")
    if (prior_status_pids is not None and probe in STATUS_OBSERVATIONS and expected == 1
            and shape == "zero" and reply_shape == "tool-success"):
        raise MissingWorkStatusChild(message, probe, prior_status_pids)
    raise RuntimeError(message)


def wait_action_release(node_pid, identity, pin, key, owner_fd, deadline):
    # Only after a real, exactly pinned child was observed. The host releases
    # its launch FD after child close, not at grace. Start forwards its frame
    # only after its resident manager also confirms the launch or reuse.
    require(re.fullmatch(rb"/proc/" + str(node_pid).encode() + rb"/fd/[0-9]+", owner_fd),
            "The observed launch descriptor was not owned by the service.")
    pid, started = key
    while time.monotonic() < deadline:
        require(process_identity(node_pid) == identity, "The observed service changed during drain.")
        try:
            require(process_identity(pid) == (node_pid, started), "The observed child identity changed during drain.")
        except (FileNotFoundError, ProcessLookupError):
            try:
                info = os.stat(owner_fd)
            except (FileNotFoundError, ProcessLookupError):
                return
            if (info.st_dev, info.st_ino) != (pin.st_dev, pin.st_ino):
                return  # The exact descriptor slot now carries a different file.
        time.sleep(0.0005)
    raise RuntimeError("The observed action child and its host descriptor did not drain.")


def observed_search_ceiling(node_pid, observed):
    # Independently sample the actual fstat-pinned Linux child during the
    # request. PID reuse, process exit or an unbounded limit is not evidence.
    if len(observed) != 1:
        return False
    (pid, start), exact = next(iter(observed.items()))
    try:
        if not exact or process_identity(pid) != (node_pid, start):
            return False
        with Path(f"/proc/{pid}/limits").open("rb") as limits:
            rows = limits.read(8192).splitlines()
        if process_identity(pid) != (node_pid, start):
            return False
    except (FileNotFoundError, ProcessLookupError):
        return False
    values = [line.split()[3:] for line in rows if line.startswith(b"Max address space ")]
    if len(values) != 1 or len(values[0]) != 3:
        return False
    soft, hard, units = values[0]
    return units == b"bytes" and soft.isdigit() and hard.isdigit() and 0 < int(soft) == int(hard) <= 768 * 1024 * 1024


def deb_exec_result(call, tool, work, operation, number, scope):
    value = call(number, "tools/call", tool("relai_work", {
        "action": "result", "operationId": operation, "maxResponseBytes": 65536, **scope,
    }), canonical=True)["structuredContent"]
    row = value.get("backgroundOperation")
    require(value.get("ok") is True and value.get("operationId") == operation and not value.get("truncated")
            and value.get("workspace") == {"alias": PROJECT_ALIAS}
            and value.get("work_id", work if number == 102 else None) == work
            and isinstance(row, dict) and row.get("operationId") == operation
            and row.get("work_id") == work and row.get("workspace") == PROJECT_ALIAS
            and row.get("tool") == "relai_exec" and row.get("status") == "completed"
            and row.get("resultAvailable") is True and row.get("resultSource") in ("live", "retained")
            and row.get("resultTruncated") is False and isinstance(row.get("result"), dict)
            and not any(key in row for key in ("isError", "retrievalInterrupted", "noticeScope", "signature",
                                               "controller", "executionKey")),
            "The installed Work Result did not match the authorized Exec operation.")
    return row["result"]


def deb_exec_reference(produced, work, size):
    reference = produced.get("stdoutOutputRef")
    require(produced.get("ok") is True and produced.get("executed") is True
            and produced.get("workspace") == PROJECT_ALIAS and produced.get("work_id", work) == work
            and produced.get("commandSucceeded") is True and type(produced.get("exitCode")) is int
            and produced["exitCode"] == 0 and produced.get("stdoutBytes") == size
            and produced.get("stdoutTruncated") is True and isinstance(reference, str)
            and re.fullmatch(r"spill_[A-Za-z0-9_-]{20,80}", reference),
            "The installed Exec did not create the expected retained stdout for this Work.")
    return reference


def prove_retained_deb_read(call, tool, work, fixture):
    # Reuse this disposable project's binary fixture; only the installed Exec
    # may mint the reference. No spill directory, key or metadata is seeded.
    size = 1000
    produced = call(26, "tools/call", tool("relai_exec", {
        "work_id": work, "executable": "/usr/bin/cat", "argv": ["read-proof.bin"], "maxOutputBytes": size,
    }), canonical=True).get("structuredContent", {})
    # The transport may return the one-second running receipt. In that
    # case consume #101 here, once, and never resubmit the command.
    pending_operation = None
    if produced.get("status") == "running":
        pending_operation = produced.get("operationId")
        require(produced.get("ok") is True and produced.get("work_id") == work
                and produced.get("workspace") == PROJECT_ALIAS and isinstance(pending_operation, str)
                and re.fullmatch(r"fallback_[A-Za-z0-9_-]{20,160}", pending_operation)
                and not any(key in produced for key in ("executed", "commandSucceeded", "exitCode", "error",
                                                        "stdoutOutputRef", "stdoutBytes", "stdoutTruncated")),
                "Invalid pending installed Exec receipt.")
        produced = deb_exec_result(call, tool, work, pending_operation, 101, {"work_id": work, "waitMs": 5000})
    reference = deb_exec_reference(produced, work, len(fixture))

    # A non-zero cursor rules out simply returning the displayed prefix. The
    # existing call observer fstats/hashes the direct child of this same service.
    offset = size
    value = call(27, "tools/call", tool("relai_read", {
        "work_id": work, "outputRef": reference, "byteOffset": offset, "maxBytes": size,
    }), canonical=True).get("structuredContent", {})
    items = value.get("items", [])
    require(value.get("ok") is True and value.get("workspace") == PROJECT_ALIAS
            and value.get("requestedCount") == value.get("returnedCount") == len(items) == 1,
            "The installed retained Read did not return a single output item for the configured workspace.")
    item = items[0]
    expected = fixture[offset:offset + size]
    require(item.get("type") == "output" and item.get("outputRef") == reference
            and item.get("bytes") == len(fixture) and item.get("byteOffset") == offset
            and item.get("returnedBytes") == size and item.get("nextOffset") == offset + size
            and item.get("truncated") is True and item.get("encoding") == "utf8" and item.get("invalidUtf8") is True
            and item.get("base64") == base64.b64encode(expected).decode("ascii")
            and item.get("content") == expected.decode("utf-8", errors="replace"),
            "The canonical retained Read did not return the exact requested stdout byte window.")

    return reference, pending_operation


def deb_result_operation(call, tool, work, reference, number, *, pending_operation=None):
    # The public list omits bodies, but the exact previously returned output
    # reference ties the receipt to the sole #26 producer without direct SQL.
    value = call(number, "tools/call", tool("relai_work", {
        "action": "status", "detail": "compact", "work_id": work,
        "operationLimit": 50, "maxResponseBytes": 65536,
    }), canonical=True)["structuredContent"]
    commands = [row for row in value.get("backgroundOperations", []) if row.get("tool") == "relai_exec"]
    receipts = [row for row in commands if row.get("resultSummary", {}).get("stdoutOutputRef") == reference]
    # #100 precedes even the withheld Exec. No second issuer may exist.
    require(value.get("ok") is True and not value.get("operationsHasMore") and len(receipts) == 1
            and (number != 100 or len(commands) == 1)
            and (pending_operation is None or receipts[0].get("operationId") == pending_operation)
            and receipts[0].get("work_id") == work and receipts[0].get("status") == "completed"
            and receipts[0].get("workspace") == PROJECT_ALIAS and "result" not in receipts[0]
            and re.fullmatch(r"fallback_[A-Za-z0-9_-]{20,160}", receipts[0].get("operationId", "")),
            "Expected exactly the original completed Exec receipt in public compact status.")
    return receipts[0]["operationId"]


def prove_selected_deb_status(call, tool, work, reference, operation):
    # Observe the exact #26 producer, first as a receipt and then with
    # its retained body. The next page must not replay the first receipt.
    args = {"action": "status", "work_id": work, "operationId": operation, "detail": "compact",
            "operationLimit": 1, "maxResponseBytes": 65536, "includeResult": False}
    params = tool("relai_work", args)
    call(148, "tools/call", params, admitted=False)
    page = call(141, "tools/call", params, canonical=True)["structuredContent"]
    row, entries = page.get("backgroundOperation", {}), page.get("backgroundOperations", [])
    cursor = page.get("operationCursor")
    require(page.get("ok") is True and page.get("work_id") == work and row.get("operationId") == operation
            and row.get("work_id") == work and row.get("workspace") == PROJECT_ALIAS
            and row.get("resultAvailable") is True and row.get("resultSummary", {}).get("stdoutOutputRef") == reference
            and "result" not in row and len(entries) == 1 and "result" not in entries[0]
            and cursor and cursor == entries[0].get("cursor"), "Status did not preserve the exact bodyless receipt.")
    detail = call(142, "tools/call", tool("relai_work", {
        **args, "operationCursor": cursor, "includeResult": True,
    }), canonical=True)["structuredContent"]
    selected = detail.get("backgroundOperation", {})
    result = selected.get("result", {})
    next_page = detail.get("backgroundOperations", [])
    require(detail.get("ok") is True and selected.get("operationId") == operation
            and selected.get("revision") == row.get("revision") and selected.get("status") == "completed"
            and result.get("executed") is True and result.get("stdoutOutputRef") == reference
            and len(next_page) == int(bool(page.get("operationsHasMore")))
            and all(item.get("operationId") != entries[0].get("operationId") and "result" not in item for item in next_page)
            and not any(key in selected for key in ("noticeScope", "signature", "controller", "executionKey")),
            "Status changed the observed operation or repeated its page.")


def prove_selected_deb_result(call, tool, work, reference, operation, size, *, pending_exec):
    scopes = [(102, {})]
    if not pending_exec:
        scopes.insert(0, (101, {"work_id": work, "waitMs": 0}))
    for number, scope in scopes:
        result = deb_exec_result(call, tool, work, operation, number, scope)
        require(deb_exec_reference(result, work, size) == reference,
                "The installed Work Result failed to return the same authorized Exec output.")
    require(deb_result_operation(call, tool, work, reference, 103) == operation,
            "Result retrieval replaced or duplicated the original Exec operation.")



def prove_selected_deb_search(call, tool, work, search_file, search_sha, search_args):
    """The real Tauri-owned service, not an isolated selector or a backend smoke."""
    name = search_file.name
    first = {"path": name, "line": 1, "text": "InstalledSearchFixture chapter 14"}
    second = {"path": name, "line": 2, "text": "SecondInstalledNeedle"}
    compact = call(50, "tools/call", tool("relai_search", search_args), canonical=True)["structuredContent"]
    require(compact.get("ok") is True and compact.get("workspace") == PROJECT_ALIAS
            and compact.get("matchCount") == 1 and compact.get("truncated") is False
            and compact.get("matches") == [first], "The installed inferred text Search did not return the exact match.")
    contextual = call(51, "tools/call", {"name": "relai_search", "arguments": {
        "work_id": work, "action": "text", "glob": name, "pattern": "installedsearchfixture (chapter|book) [0-9]+",
        "ignoreCase": True, "mode": "context", "contextBefore": 0, "contextAfter": 1, "maxBytes": 1000,
    }}, canonical=True)["structuredContent"]
    files = contextual.get("files", [])
    require(contextual.get("ok") is True and contextual.get("workspace") == PROJECT_ALIAS
            and contextual.get("matches") == [first] and len(files) == 1 and files[0].get("path") == name
            and files[0].get("sha256") == search_sha and len(files[0].get("ranges", [])) == 1
            and files[0]["ranges"][0].get("content") == first["text"] + "\n" + second["text"],
            "Work-inferred text Search did not return the exact authenticated context and file digest.")
    nested = call(52, "tools/call", tool("relai_compose", {"work_id": work, "code":
        "const value = await tools.relai_search(" + json.dumps(search_args) + "); text(value);"}),
        canonical=True)["structuredContent"]
    calls, outputs = nested.get("calls", []), nested.get("outputs", [])
    require(nested.get("ok") is True and len(calls) == len(outputs) == 1
            and calls[0].get("tool") == "relai_search" and calls[0].get("ok") is True
            and json.loads(outputs[0]["text"]).get("matches") == [first],
            "The installed Compose route did not complete its one nested text Search.")
    batch = call(53, "tools/call", tool("relai_search", {
        "action": "text", "glob": name, "mode": "compact",
        "queries": ["(?<=Installed)SearchFixture", "Second(?=InstalledNeedle)", "Second(?=InstalledNeedle)"],
        "maxResults": 4, "maxBytes": 2000,
    }), canonical=True)["structuredContent"]
    require(batch.get("ok") is True and batch.get("workspace") == PROJECT_ALIAS and batch.get("queryCount") == 2
            and [row.get("matches") for row in batch.get("results", [])] == [[first], [second]]
            and digest(search_file) == search_sha,
            "Installed batched text Search lost a query, emitted a duplicate or changed the fixture.")


def review_inventory(bucket):
    if not os.path.lexists(bucket):
        return {}
    for directory in (bucket.parent, bucket):
        pin = directory.lstat()
        require(stat.S_ISDIR(pin.st_mode) and pin.st_uid == os.geteuid() and not pin.st_mode & 0o077,
                "The installed Checkpoint shelf is not private.")
    records = {}
    for file in bucket.iterdir():
        pin = file.lstat()
        require(stat.S_ISREG(pin.st_mode) and pin.st_nlink == 1 and pin.st_uid == os.geteuid()
                and stat.S_IMODE(pin.st_mode) == 0o600 and pin.st_size <= 64 * 1024 * 1024,
                "The installed Checkpoint record is not a private regular file.")
        records[file.name] = (pin.st_dev, pin.st_ino, digest(file))
    return records


def tidy_inventory(state):
    records = review_inventory(state / "workspace-tidy" / PROJECT_ALIAS)
    log = state / "operation-journal" / (PROJECT_ALIAS + ".jsonl")
    rows = [json.loads(line) for line in log.read_bytes().splitlines()] if log.exists() else []
    return records, [entry for entry in rows if entry.get("type") == "workspace_tidy_plan"]


def tidy_stat_date(mtime_ns):
    # The stock non-bigint Node fs.Stats date uses Math.round(mtimeMs).
    # Compute the exact expected ISO string, including a second rollover.
    sec, ns = divmod(mtime_ns, 1_000_000_000)
    value = float(sec) * 1000.0 + ns / 1_000_000.0
    whole = math.floor(value)
    millis = whole + int(value - whole >= 0.5)
    stamp = datetime(1970, 1, 1, tzinfo=timezone.utc) + timedelta(milliseconds=millis)
    return stamp.isoformat(timespec="milliseconds").replace("+00:00", "Z")


def require_work_edit(edited, work, target):
    require(edited.get("ok") is True and edited.get("workspace") == PROJECT_ALIAS
            and edited.get("work_id") == work and edited.get("path") == target.name
            and edited.get("plannerPath") == "write" and edited.get("mutationEffect") == "applied"
            and edited.get("changedFiles") == [target.name]
            and not any(key in edited for key in ("root", "content", "recipes", "editOpen", "editPrepare", "writeId")),
            "Edit did not return its exact scoped mutation.")


def prove_selected_deb_tidy_plan(call, tool, project, work, state, node_pid, owner):
    mode, operation = "session_untracked", "workspaceTidyPlan"
    explicit = tool("relai_changes", {"work_id": work, "action": "tidy_plan", "mode": mode})
    inferred = {"name": "relai_changes", "arguments": {"work_id": work, "maxCandidates": 1.9}}
    ambient, target = project / "tidy-ambient.txt", project / "tidy-owned.txt"
    content = "Synthetic Tidy Plan test file.\n"
    with ambient.open("xb") as stream:
        stream.write(b"Ambient file.\n")
    require(not os.path.lexists(target), "A Tidy Plan fixture file already exists.")
    initial = tidy_inventory(state)
    call(168, "tools/call", explicit, admitted=False)
    require(tidy_inventory(state) == initial, "Unauthenticated Tidy Plan wrote state.")

    def issue(number, params, expected):
        plans, entries = tidy_inventory(state)
        start = int(time.time() * 1000)
        data = call(number, "tools/call", params, canonical=True)["structuredContent"]
        identifier = data.get("planId", "")
        require(data.get("ok") is True and data.get("operation") == operation and data.get("workspace") == PROJECT_ALIAS
                and re.fullmatch(r"tidy_[a-z0-9]+_[a-f0-9]{12}", identifier) and data.get("ttlSeconds") == 900
                and data.get("candidateCount") == len(expected) and data.get("skippedCount") == 0
                and data.get("candidates", []) == expected and not data.get("skipped")
                and not any(k in data for k in ("root", "taskId", "planJson", "tidyProbe", "changedFiles")),
                "Installed Tidy Plan did not preserve the public, exclusive candidate list.")
        after, rows = tidy_inventory(state)
        name = identifier + ".json"
        require(name not in plans and name in after and after == {**plans, name: after[name]}
                and len(rows) == len(entries) + 1 and rows[:-1] == entries,
                "One installed Tidy Plan did not create exactly one new private file and journal entry.")
        plan = json.loads((state / "workspace-tidy" / PROJECT_ALIAS / name).read_bytes())
        created = datetime.fromisoformat(plan["createdAt"])
        expires = datetime.fromisoformat(data["expiresAt"])
        require(start <= round(created.timestamp() * 1000) <= int(time.time() * 1000)
                and expires - created == timedelta(minutes=15) and plan == {
                    "id": identifier, "workspace": PROJECT_ALIAS, "root": str(project), "taskId": work, "mode": mode,
                    "createdAt": plan["createdAt"], "expiresAt": data["expiresAt"], "candidates": expected, "skipped": [],
                } and rows[-1] == {
                    "id": identifier, "ts": rows[-1]["ts"], "workspace": PROJECT_ALIAS, "root": str(project),
                    "type": "workspace_tidy_plan", "ok": True, "paths": [],
                    "results": [{"operation": operation, "mode": mode, "candidateCount": len(expected)}],
                }, "Installed Tidy Plan persisted the wrong scope, expiry or operation.")

        return identifier

    empty = issue(160, explicit, [])
    # The only candidate is an inert fixture created here via the real
    # authenticated Work writer. Never seed ownership or journal rows.
    edit = tool("relai_edit", {
        "work_id": work, "path": target.name, "content": content, "runChecks": False,
    })
    call(508, "tools/call", edit, admitted=False)
    require(not os.path.lexists(target), "An unauthenticated Edit created a file.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(509, "tools/call", edit, refusal="edit")
        require(not os.path.lexists(target), "Withheld Edit used a legacy writer.")
        print("RELAI_INSTALLED_DEB_EDIT_OWNER_LOSS=same-app authenticated denied unchanged", flush=True)
    edited = call(162, "tools/call", edit, canonical=True)["structuredContent"]
    require_work_edit(edited, work, target)
    pin = target.lstat()
    require(stat.S_ISREG(pin.st_mode) and target.read_bytes() == content.encode(), "Work did not own an exact edit.")
    selected = issue(161, inferred, [{"path": target.name, "action": "tidy_untracked_file", "status": "untracked",
                           "owner": "session", "reason": "untracked file owned by the current workspace session",
                           "sha256": digest(target), "sizeBytes": pin.st_size,
                           "modifiedAt": tidy_stat_date(pin.st_mtime_ns)}])
    require(target.read_bytes() == content.encode() and ambient.read_bytes() == b"Ambient file.\n",
            "Tidy Plan changed a workspace file.")
    journal = state / "operation-journal" / (PROJECT_ALIAS + ".jsonl")
    def rows():
        return [r for r in map(json.loads, journal.read_bytes().splitlines())
                if r.get("type") in ("workspace_tidy_clear", "workspace_tidy_apply")]

    selected_sha = digest(target)
    explicit_run = tool("relai_changes", {"action":"tidy_run", "work_id":work, "planId":empty})
    implicit_run = {"name":"relai_changes", "arguments":{"work_id":work, "planId":selected}}
    def snapshot():
        return tidy_inventory(state), rows(), target.lstat().st_ino, digest(target), digest(ambient)
    prior = snapshot()
    call(478, "tools/call", implicit_run, admitted=False)
    require(snapshot() == prior, "Unauthenticated Tidy Run changed state.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(479, "tools/call", implicit_run, refusal="tidy-run")
            require(snapshot() == prior, "Tidy Run used a legacy fallback or consumed a plan while withheld.")
        print("RELAI_INSTALLED_DEB_TIDY_RUN_OWNER_LOSS=same-app authenticated implicit-denied unchanged-target-plan-journal",
              flush=True)
    for number, params, plan_id, paths in [(470, explicit_run, empty, []), (471, implicit_run, selected, [target.name])]:
        plans, entries = tidy_inventory(state)
        old = rows()
        require(plans.pop(plan_id + ".json", None) is not None, "Expected a current authorized plan.")
        result = call(number, "tools/call", params, canonical=True)["structuredContent"]
        expected = [{"path":target.name, "action":"tidied_untracked_file",
                     "sha256":selected_sha, "sizeBytes":pin.st_size}] if paths else []
        require(result.get("ok") is True and result.get("operation") == "workspaceTidyApply"
                and result.get("appliedCount") == len(paths) and result.get("applied", []) == expected
                and result.get("changedFiles", []) == paths and result.get("changed") is bool(paths)
                and result.get("mutationEffect") == ("applied" if paths else "none")
                and not any(k in result for k in ("root", "taskId", "tidyProbe", "work_id", "planId")),
                "Tidy Run returned an incorrect public result.")
        after = rows()
        require(tidy_inventory(state) == (plans, entries) and after[:len(old)] == old
                and [r["type"] for r in after[len(old):]] == (["workspace_tidy_clear"] if paths else []) + ["workspace_tidy_apply"]
                and all(r["paths"] == paths and r["ok"] is True and r["workspace"] == PROJECT_ALIAS
                        and r["root"] == str(project) for r in after[len(old):])
                and after[-1]["id"] == plan_id and after[-1]["results"] == [
                    {"operation":"workspaceTidyApply", "appliedCount":len(paths)}]
                and (not os.path.lexists(target) if paths else (target.lstat().st_ino == pin.st_ino and digest(target) == selected_sha))
                and ambient.read_bytes() == b"Ambient file.\n", "Tidy Run changed an unclaimed file or wrote the wrong journal.")



def prove_deb_local_draft(call, tool, project, work, file, node_pid, owner):
    # Both commits and this non-network repository belong to the existing
    # disposable review. Keep the repository live for the same-app negative.
    def inventory():
        return [digest(project / name) for name in (".git/config", ".git/HEAD", ".git/refs/heads/main", file.name)]

    before = inventory()
    explicit = tool("relai_publish", {"action": "draft_pr", "base": "HEAD~1", "head": "HEAD"})
    inferred = {"name": "relai_publish", "arguments": {
        "work_id": work, "base": "HEAD~1", "title": "  Local draft  ", "body": "  Local text only.  ",
    }}
    call(338, "tools/call", explicit, admitted=False)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(339, "tools/call", tool("relai_publish", {
                **explicit["arguments"], "title": "Unused private draft",
            }), refusal="draft-pr")
        require(inventory() == before, "Withheld local draft modified its repository.")
    for number, params in ((330, explicit), (331, inferred)):
        result = call(number, "tools/call", params, canonical=True)["structuredContent"]
        title = "Merge HEAD into HEAD~1" if number == 330 else "Local draft"
        body = ("## Summary\n\n- Changes prepared from `1` file(s)\n\n## Files\n\n- `" + file.name + "`"
                if number == 330 else "Local text only.")
        require(result.get("ok") is True and result.get("workspace") == PROJECT_ALIAS
                and result.get("draftOnly") is True and result.get("remoteChanged") is False
                and result.get("emptyDiff") is False and result.get("changedFileCount") == 1
                and result.get("changedFiles") == [file.name] and result.get("title") == title and result.get("body") == body
                and result.get("diff", {}).get("exitCode") == 0 and "+Review baseline." in result["diff"].get("stdout", "")
                and result.get("head") == (None if number == 330 else "main")
                and "base" not in result and "work_id" not in result and inventory() == before,
                "The local PR draft did not preserve the reviewed commits, text or repository.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_DRAFT_PR_OWNER_LOSS=same-app authenticated denied restored local-only", flush=True)


def prove_deb_restore(call, tool, project, work, file, current, staged, git, node_pid, owner):
    # This is the same disposable repository as Checkpoint. Its staged
    # version is distinct from HEAD, which makes the source observable.
    require(file == project / "replay-notes.txt" and file.is_file() and not file.is_symlink(),
            "Restore is restricted to the synthetic tracked fixture.")

    def verify(expected):
        require(file.read_bytes() == expected and (project / "tidy-ambient.txt").read_bytes() == b"Ambient file.\n",
                "Installed Restore changed an unselected file or did not preserve the selected bytes.")
        git("show", ":" + file.name, expected=staged)

    explicit = tool("relai_changes", {"action": "restore", "independent": True, "paths": [file.name, file.name]})
    inferred = {"name": "relai_changes", "arguments": {"work_id": work, "paths": [file.name]}}
    call(468, "tools/call", explicit, admitted=False)
    verify(current)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(469, "tools/call", explicit, refusal="restore")
        verify(current)
    for number, params in ((460, explicit), (461, inferred)):
        data = call(number, "tools/call", params, canonical=True)["structuredContent"]
        require(data.get("ok") is True and data.get("workspace") == PROJECT_ALIAS and data.get("exitCode") == 0
                and data.get("mutationEffect") == "unknown" and data.get("possibleChangedFiles") == [file.name],
                "Installed Restore did not report the exact bounded Git mutation.")
        verify(staged)
        file.write_bytes(current)
    verify(current)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_RESTORE_OWNER_LOSS=same-app authenticated denied restored index-preserved", flush=True)


COMMIT_FIXTURE_PATH = "commit-opaque/commit-owned.txt"
COMMIT_FIXTURE_UNIFIED_PATCH = (f"--- /dev/null\n+++ b/{COMMIT_FIXTURE_PATH}\n"
                                "@@ -0,0 +1 @@\n+Single local fixture change.\n")


def prove_deb_commit(call, tool, project, work, file, current, staged, git, node_pid, owner):
    # Only the new local repository from issue_deb_review, with no remotes,
    # user identity, hooks, signing key, or network dependency from the host.
    target = project / COMMIT_FIXTURE_PATH
    require(not os.path.lexists(target) and file == project / "replay-notes.txt",
            "Commit requires fresh isolated fixture paths.")
    git("remote", expected=b"")
    old_head = git("rev-parse", "HEAD")
    # Normal Git reports only the opaque untracked directory. Its exact
    # Work-owned leaf requires the independent literal status guest.
    target.parent.mkdir(mode=0o700)
    content = b"Single local fixture change.\n"
    # The ordinary EDIT setup still acquires precisely the one Work-owned
    # file. Its unified form separately observes the pinned Git worktree.
    edit = tool("relai_edit", {
        "work_id": work, "updateText": COMMIT_FIXTURE_UNIFIED_PATCH, "runChecks": False, "returnDiff": False,
    })
    call(486, "tools/call", edit, admitted=False)
    require(not os.path.lexists(target), "Unauthenticated unified Edit changed its target.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(487, "tools/call", edit, refusal="edit")
        require(not os.path.lexists(target), "Withheld unified Edit changed its target.")
    edited = call(485, "tools/call", edit, canonical=True)["structuredContent"]
    require(edited.get("ok") is True and edited.get("workspace") == PROJECT_ALIAS
            and edited.get("work_id") == work and edited.get("operation") == "applyPatch"
            and edited.get("plannerPath") == "apply-update" and edited.get("mutationEffect") == "applied"
            and edited.get("changedFiles") == [COMMIT_FIXTURE_PATH]
            and not any(key in edited for key in ("sourceFormat", "touchedPaths", "writeId",
                                                   "updateText", "editWorktree", "coordinator", "rootIdentity")),
            "The installed unified Edit did not produce exactly its Work-owned target.")

    def inventory():
        require(not os.path.lexists(project / ".git/index.lock")
                and not any((project / ".git").glob("index.relai-*")),
                "Local Commit left a visible lock or private index in a completed fixture turn.")
        return [digest(project / name) for name in
                (".git/HEAD", ".git/refs/heads/main", ".git/config", ".git/index", COMMIT_FIXTURE_PATH)]

    def unrelated():
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == content
                and file.read_bytes() == current and not os.path.lexists(project / ".git/index.lock"),
                "Local Commit changed unrelated data or left a visible index lock.")
        git("show", ":" + file.name, expected=staged)
        git("remote", expected=b"")

    unrelated()
    before = inventory()
    message = "One bounded local change"
    args = {"work_id": work, "paths": [COMMIT_FIXTURE_PATH, COMMIT_FIXTURE_PATH], "message": message}
    actual = {"name": "relai_publish", "arguments": args}
    call(488, "tools/call", actual, admitted=False)
    require(inventory() == before, "Unauthenticated Commit changed HEAD, the index or fixture.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(489, "tools/call", actual, refusal="commit")
        require(inventory() == before, "Withheld Commit changed HEAD, the index or fixture.")
        unrelated()
    dry = tool("relai_publish", {**args, "action": "commit", "dryRun": True})
    for number, params in ((480, dry), (481, actual)):
        result = call(number, "tools/call", params, canonical=True)["structuredContent"]
        require(result.get("ok") is True and result.get("workspace") == PROJECT_ALIAS
                and result.get("paths") == [COMMIT_FIXTURE_PATH]
                and not {"message", "dryRun", "work_id"}.intersection(result),
                "Installed Commit did not select the exact local Work path.")
        unrelated()
        status = result.get("statusBefore", {})
        require(status.get("ok") is True and status.get("repositoryHead") == old_head.decode().strip()
                and COMMIT_FIXTURE_PATH in status.get("changedFiles", [])
                and any(entry.get("path") == COMMIT_FIXTURE_PATH and entry.get("untracked") is True
                        for entry in status.get("statusEntries", [])),
                "Commit did not recover the exact untracked leaf from the bounded status observation.")
        if number == 480:
            # HTTP prunes matching request echoes. Prove the dry-run by
            # effect and bytes; the live subject is read directly from Git.
            require(result.get("mutationEffect") == "none"
                    and not {"commit", "committed", "head"}.intersection(result)
                    and inventory() == before,
                    "Commit dry-run did not preserve HEAD, the index and fixture.")
        else:
            head = git("rev-parse", "HEAD")
            require(head != old_head and result.get("committed") is True
                    and result.get("head") == head.decode().strip()
                    and result.get("mutationEffect") == "applied" and result.get("indexReconciled") is True
                    and result.get("statusAfter", {}).get("repositoryHead") == head.decode().strip()
                    and COMMIT_FIXTURE_PATH not in result.get("statusAfter", {}).get("changedFiles", [])
                    and all(inventory()[i] == before[i] for i in (0, 2, 4)),
                    "Commit did not return the single published local HEAD or preserve its scope.")
            git("rev-parse", "HEAD^", expected=old_head)
            git("diff-tree", "--no-commit-id", "--name-only", "-r", "-z", "HEAD",
                expected=COMMIT_FIXTURE_PATH.encode() + b"\0")
            git("show", "HEAD:" + COMMIT_FIXTURE_PATH, expected=content)
            git("show", ":" + COMMIT_FIXTURE_PATH, expected=content)
            git("log", "-1", "--format=%s", expected=message.encode() + b"\n")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_COMMIT_OWNER_LOSS=same-app authenticated denied restored scoped-index", flush=True)


def prove_deb_push(call, project, work, git, node_pid, owner):
    # One real publication to a fresh bare local fixture, no network or credentials.
    positive, unauthenticated, withheld = 490, 496, 497
    git("remote", expected=b"")
    config = project / ".git/config"
    require(config.is_file() and not config.is_symlink(), "Expected a private seeded repository.")
    original = config.read_bytes()
    index = (project / ".git/index").read_bytes()
    git("rev-parse", "--abbrev-ref", "HEAD", expected=b"main\n")
    branch, remote = "main", "origin"
    with tempfile.TemporaryDirectory(prefix="relai-push-local-", dir=project.parent) as temporary:
        bare = Path(temporary) / "disposable.git"
        git("init", "--bare", "--template=", str(bare))
        git("config", "--local", "protocol.allow", "never")
        git("config", "--local", "protocol.file.allow", "always")
        hooks = Path(temporary) / "hooks"
        hooks.mkdir(mode=0o700)
        pre_push = hooks / "pre-push"
        pre_push.write_bytes(b'#!/bin/sh\nprintf "inert\\n" > "$0.ran"\nexit 91\n')
        pre_push.chmod(0o700)
        hook_marker = hooks / "pre-push.ran"
        git("config", "--local", "core.hooksPath", str(hooks))
        try:
            git("remote", "add", remote, str(bare))
            git("remote", expected=b"origin\n")
            git("remote", "get-url", "--push", "--all", remote, expected=os.fsencode(bare) + b"\n")
            head = git("rev-parse", "--verify", "refs/heads/" + branch).strip()
            def remote_refs():
                return git("--git-dir=" + str(bare), "for-each-ref", "--format=%(objectname) %(refname)", "refs/heads")
            params = {"name": "relai_publish", "arguments": {
                "action": "push", "work_id": work, "remote": remote, "setUpstream": True,
            }}
            require(not remote_refs(), "The installed Git Push target must be an empty fixture remote.")
            allowed_config = config.read_bytes()
            call(unauthenticated, "tools/call", params, admitted=False)
            if WITHHELD_OBSERVER_ORIGIN is not None:
                with withheld_deb_owner(node_pid, owner):
                    call(withheld, "tools/call", params, refusal="push")
            require(not remote_refs() and config.read_bytes() == allowed_config
                    and (project / ".git/index").read_bytes() == index,
                    "An unauthenticated or withheld Push changed the remote refs, config or index.")
            value = call(positive, "tools/call", params, canonical=True)["structuredContent"]
            require(value.get("ok") is True and value.get("workspace") == PROJECT_ALIAS
                    and value.get("push", {}).get("exitCode") == 0
                    and value.get("branch") == branch
                    and not {"remote", "setUpstream", "work_id"}.intersection(value)
                    and remote_refs() == head + b" refs/heads/" + branch.encode() + b"\n"
                    and not hook_marker.exists()
                    and (project / ".git/index").read_bytes() == index,
                    "Installed Git Push did not publish exactly the disposable branch.")
            git("config", "--local", "--get", "branch." + branch + ".remote", expected=b"origin\n")
            git("config", "--local", "--get", "branch." + branch + ".merge",
                expected=b"refs/heads/" + branch.encode() + b"\n")
        finally:
            git("remote", "remove", remote)
            config.write_bytes(original)
        require(config.read_bytes() == original and (project / ".git/index").read_bytes() == index,
                "The Push fixture did not restore Git configuration and index.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_PUSH_OWNER_LOSS=same-app authenticated denied restored bare-local-only", flush=True)


NONREPO_EDIT_PATH = "nonrepo-owned.txt"
NONREPO_EDIT_PATCH = f"--- /dev/null\n+++ b/{NONREPO_EDIT_PATH}\n@@ -0,0 +1 @@\n+Inert worktree denial fixture.\n"


def require_git_worktree_denial(reply):
    result = reply.get("result", {})
    value = result.get("structuredContent", {})
    require("error" not in reply and result.get("isError") is True and value.get("ok") is False
            and value.get("error") == f"Workspace '{PROJECT_ALIAS}' is not a git work tree."
            and not any(key in value for key in ("errorCode", "diff", "changedFiles", "paths", "head",
                                                 "mutationEffect", "plannerPath", "remoteChanged")),
            "The installed Rust worktree check did not refuse the non-repository without a legacy fallback.")


def prove_deb_git_worktree_denials(call, tool, project, work):
    # The preceding positive probes already proved the same Work and Git
    # scope. Only its synthetic metadata has been parked; do not modify it
    # while checking that the selected Rust admissions reject this cwd.
    target = project / NONREPO_EDIT_PATH
    require(not os.path.lexists(project / ".git") and not os.path.lexists(target),
            "Worktree denial requires the inert non-Git fixture.")
    draft = tool("relai_publish", {"action": "draft_pr", "base": "HEAD~1", "head": "HEAD"})
    edit = tool("relai_edit", {"work_id": work, "updateText": NONREPO_EDIT_PATCH,
                             "runChecks": False, "returnDiff": False})
    call(332, "tools/call", draft)
    call(482, "tools/call", edit)
    require(not os.path.lexists(project / ".git") and not os.path.lexists(target),
            "A refused Git action changed the non-Git fixture.")


def issue_deb_review(call, tool, project, work, bucket, node_pid, owner):
    # A genuine public checkpoint of one disposable tracked file. The working
    # tree is then changed and our temporary Git metadata parked outside the
    # workspace, preserving the existing non-Git Search and Read fixtures.
    repository = project / ".git"
    require(not os.path.lexists(repository), "Expected a private non-Git smoke workspace.")
    file = project / "replay-notes.txt"
    saved = 'ReplayFixture "café 雪"'
    current = b"Working tree changed after checkpoint issuance.\n"
    with tempfile.TemporaryDirectory(prefix="relai-review-", dir=project.parent) as temporary:
        def git(*args, expected=None):
            completed = subprocess.run(
                ["/usr/bin/git", *args], cwd=project, timeout=10, stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL, check=False,
                env={"HOME": temporary, "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
                     "GIT_CONFIG_GLOBAL": "/dev/null", "LC_ALL": "C"})
            require(completed.returncode == 0, "Could not prepare the isolated review fixture.")
            if expected is not None:
                require(completed.stdout == expected, "Review repository differs from its exact expected Git state.")
            return completed.stdout

        git("init", "--initial-branch=main", "--template=")
        git("config", "--local", "user.name", "Replay Fixture")
        git("config", "--local", "user.email", "fixture@example.invalid")
        git("-c", "user.name=Replay Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "--no-gpg-sign", "--allow-empty", "-m", "Empty parent")
        with file.open("xb") as stream:
            stream.write(b"Review baseline.\n")
        git("add", "--", file.name)
        git("-c", "user.name=Replay Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "--no-gpg-sign", "-m", "Baseline")
        file.write_bytes((saved + "\n").encode())
        explicit = tool("relai_changes", {"action": "checkpoint", "path": file.name, "scope": "workspace"})
        before = review_inventory(bucket)
        call(68, "tools/call", explicit, admitted=False)
        require(review_inventory(bucket) == before, "An unauthorized Checkpoint wrote a record.")
        issued = call(64, "tools/call", explicit, canonical=True)["structuredContent"]
        require(issued.get("ok") is True and issued.get("workspace") == PROJECT_ALIAS
                and issued.get("replayed") is False and "+" + saved in issued.get("diff", "")
                and re.fullmatch(r"review_[A-Za-z0-9_-]{32}", issued.get("checkpointId", ""))
                and re.fullmatch(r"[a-f0-9]{64}", issued.get("payloadSha256", ""))
                and issued.get("createdAt"), "The installed public issuer did not save the tracked review.")
        # No workspace or scope argument: only this Work's owned files can
        # enter the receipt. The fixture was edited outside the service.
        scoped = call(66, "tools/call", {"name": "relai_changes", "arguments": {
            "action": "checkpoint", "work_id": work,
        }}, canonical=True)["structuredContent"]
        require(scoped.get("ok") is True and scoped.get("workspace") == PROJECT_ALIAS
                and scoped.get("reviewScope") == "task" and scoped.get("replayed") is False
                and scoped.get("checkpointId") != issued["checkpointId"]
                and re.fullmatch(r"review_[A-Za-z0-9_-]{32}", scoped.get("checkpointId", ""))
                and saved not in scoped.get("diff", ""),
                "The installed task Checkpoint widened its scope or returned the wrong identity.")
        now = review_inventory(bucket)
        expected = {value["checkpointId"] + ".json" for value in (issued, scoped)}
        require(set(now) - set(before) == expected and all(now.get(k) == v for k, v in before.items()),
                "The installed Checkpoint did not add exactly one immutable record per request.")
        for value, scope in ((issued, "workspace"), (scoped, "task")):
            record = json.loads((bucket / (value["checkpointId"] + ".json")).read_bytes())
            payload = record["payload"]
            encoded = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode()
            require(record.get("schemaVersion") == 1 and record.get("workspaceKey") == bucket.name
                    and all(record.get(k) == value.get(k) for k in ("workspace", "checkpointId", "createdAt", "payloadSha256"))
                    and record["payloadSha256"] == hashlib.sha256(encoded).hexdigest()
                    and payload.get("reviewedScope") == scope and payload.get("sensitiveValuesReturned") is False
                    and (file.name in payload["reviewedFiles"]) == (scope == "workspace")
                    and not any(k in value for k in ("workspaceKey", "checkpointJson", "principalFingerprint")),
                    "The installed Checkpoint body, digest, owner or scope was incorrect.")
        # Exercise the real public Git paths before parking the temporary
        # index. Independent inventory and scope checks are not Replay calls.
        live = tool("relai_changes", {"action": "diff", "path": file.name})
        call(138, "tools/call", live, admitted=False)
        direct = call(130, "tools/call", live, canonical=True)["structuredContent"]
        require(direct.get("ok") is True and direct.get("workspace") == PROJECT_ALIAS
                and direct.get("reviewedFiles") == [file.name] and direct.get("diff") == issued["diff"]
                and direct.get("reviewHash") == hashlib.sha256((issued["diff"] + "[]").encode()).hexdigest()
                and "checkpointId" not in direct, "Live Diff did not return the exact tracked bytes and receipt.")
        bound = call(131, "tools/call", {"name": "relai_changes", "arguments": {"work_id": work}},
                     canonical=True)["structuredContent"]
        require(bound.get("ok") is True and bound.get("reviewScope") == "task"
                and "reviewedFiles" not in bound and file.name in bound["excludedWorkspaceFiles"]
                and bound.get("diff") == "" and bound.get("reviewHash") == hashlib.sha256(b"[]").hexdigest(),
                "Implicit task Diff disclosed unrelated changes.")
        git("add", "--", file.name)
        file.write_bytes(current)
        staged = call(132, "tools/call", tool("relai_changes", {
            "path": file.name, "staged": True,
        }), canonical=True)["structuredContent"]
        require(staged.get("ok") is True and "staged" not in staged
                and staged.get("reviewHash") == direct["reviewHash"] and staged.get("diff") == direct["diff"],
                "Implicit staged Diff returned the wrong version.")
        sensitive = project / ".env.diff-fixture"
        with sensitive.open("xb") as stream:
            stream.write(b"DEMO_KEY=diff-fixture-value\n")
        try:
            redacted = call(133, "tools/call", tool("relai_changes", {
                "action": "diff", "path": sensitive.name, "redactSensitive": True,
            }), canonical=True)["structuredContent"]
            expected = [{"path": sensitive.name, "classification": "environment", "status": "modified",
                         "availability": "available", "beforeAvailability": "absent", "afterAvailability": "available",
                         "addedKeys": ["DEMO_KEY"], "removedKeys": [], "changedKeys": [],
                         "malformedLinesBefore": [], "malformedLinesAfter": [], "valuesReturned": False}]
            encoded = json.dumps(expected, separators=(",", ":")).encode()
            require(redacted.get("ok") is True and redacted.get("sensitiveReview") == expected
                    and redacted.get("diff") == "" and "diff-fixture-value" not in json.dumps(redacted)
                    and redacted.get("reviewHash") == hashlib.sha256(encoded).hexdigest(),
                    "Redacted Diff did not return the exact key-only review.")
        finally:
            sensitive.unlink()
        require(review_inventory(bucket) == now, "Live Diff changed the saved review shelf.")
        prove_selected_deb_tidy_plan(call, tool, project, work, bucket.parent.parent, node_pid, owner)
        require(review_inventory(bucket) == now, "Tidy Plan changed the saved review shelf.")
        prove_deb_local_draft(call, tool, project, work, file, node_pid, owner)
        require(review_inventory(bucket) == now, "Local PR draft changed the saved review shelf.")
        prove_deb_restore(call, tool, project, work, file, current, (saved + "\n").encode(), git, node_pid, owner)
        require(review_inventory(bucket) == now, "Restore changed the saved review shelf.")
        prove_deb_commit(call, tool, project, work, file, current, (saved + "\n").encode(), git, node_pid, owner)
        require(review_inventory(bucket) == now, "Commit changed the saved review shelf.")
        prove_deb_push(call, project, work, git, node_pid, owner)
        require(review_inventory(bucket) == now, "Push changed the saved review shelf.")
        repository.rename(Path(temporary) / "metadata")
        prove_deb_git_worktree_denials(call, tool, project, work)
        require(review_inventory(bucket) == now, "Refused Git admission changed the review shelf.")
    return issued, file, current


def prove_selected_deb_replay(call, tool, fresh, fixture):
    issued, file, current = fixture
    checkpoint = issued["checkpointId"]
    explicit = tool("relai_changes", {"action": "replay", "checkpointId": checkpoint})
    inferred = {"name": "relai_changes", "arguments": {"work_id": fresh, "checkpointId": checkpoint}}
    call(63, "tools/call", explicit, admitted=False)
    for number, params in ((60, explicit), (61, inferred)):
        value = call(number, "tools/call", params, canonical=True)["structuredContent"]
        require(value.get("ok") is True and value.get("replayed") is True
                and all(value.get(key) == issued[key] for key in ("workspace", "createdAt", "payloadSha256", "diff"))
                and not any(key in value for key in ("workspaceKey", "replayJson", "work_id", "checkpointId"))
                and file.read_bytes() == current, "The installed Replay did not return the saved public review.")


def deb_started_process(call, tool, work, observed):
    # Resilient HTTP Start's outer receipt is live and scoped by principal +
    # workspace, not indexed by Work. Never resubmit Start or guess a process.
    # The resilient HTTP wrapper stamps its issued fallback UUID on both
    # the inline success and the live result returned through #104.
    operation = observed.get("operationId")
    require(isinstance(operation, str) and re.fullmatch(
        r"fallback_[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", operation),
        "Invalid fixture Start operation identity.")
    pending = "processId" not in observed
    started = observed
    if pending:
        require(observed.get("ok") is True and observed.get("status") == "running"
                and observed.get("workspace") == PROJECT_ALIAS and observed.get("work_id", work) == work
                and not any(key in observed for key in ("pid", "workSessionId", "canArchiveRecovery", "error")),
                "Invalid pending fixture Start receipt.")
        value = call(104, "tools/call", tool("relai_work", {
            "action": "result", "operationId": operation, "waitMs": 5000, "maxResponseBytes": 65536,
        }), canonical=True)["structuredContent"]
        row = value.get("backgroundOperation")
        require(value.get("ok") is True and value.get("operationId") == operation and not value.get("truncated")
                and value.get("workspace") == {"alias": PROJECT_ALIAS} and value.get("work_id", work) == work
                and isinstance(row, dict) and row.get("operationId") == operation and row.get("tool") == "relai_process"
                and row.get("workspace") == PROJECT_ALIAS and row.get("work_id", work) == work
                and row.get("status") == "completed" and row.get("resultSource") == "live"
                and row.get("resultAvailable") is True and row.get("resultTruncated") is False
                and not any(key in row for key in ("isError", "retrievalInterrupted", "noticeScope", "controller", "signature"))
                and isinstance(row.get("result"), dict), "The installed Start result did not match its issued receipt.")
        started = row["result"]
    process_id = started.get("processId")
    require(isinstance(process_id, str) and re.fullmatch(r"proc_[\w-]{20,160}", process_id, flags=re.ASCII),
            "Invalid fixture process identity.")
    require(started.get("ok") is True and started.get("status") == "running"
            and started.get("workspace") == PROJECT_ALIAS and started.get("workSessionId") == work
            and started.get("work_id", work) == work and started.get("lifecycle") == "task"
            and started.get("kind") == "interactive" and started.get("reused") is False
            and type(started.get("pid")) is int and started["pid"] > 0
            and started.get("operationId") == operation
            and not any(key in started for key in ("canArchiveRecovery", "error")),
            "The installed fixture guest did not start in the admitted Work.")
    return process_id, pending


def prove_selected_deb_process_read(call, tool, work, node_pid, owner, state):
    # Use the existing direct, shell-free command and a bounded input only.
    # Test Write against this same live guest, then stop it before archived Read.
    payload = "a" * 1000 + "managed-log-tail\n"
    start_tool = tool("relai_process", {
        "action": "start", "executable": "/usr/bin/cat", "input": payload,
        "kind": "interactive", "purpose": "Verify installed process output", "lifecycle": "task",
        "work_id": work, "startupWaitMs": 600, "reuseExisting": False,
    })
    started = call(73, "tools/call", start_tool, canonical=True)["structuredContent"]
    process_id, pending = deb_started_process(call, tool, work, started)
    args = {"action": "read", "processId": process_id, "maxBytes": 1000}
    try:
        live = call(74, "tools/call", tool("relai_process", args), canonical=True)["structuredContent"]
        out = live.get("stdout", {})
        require(live.get("processId") == process_id and live.get("status") == "running"
                and live.get("metadataRevision") and live.get("workspace") == PROJECT_ALIAS
                and out.get("text") == payload[:1000] and out.get("nextOffset") == 1000
                and out.get("truncated") is True and out.get("totalBytes") == len(payload)
                and live.get("stderr", {}).get("nextOffset") == 0
                and not any(key in live for key in ("stdoutPath", "stderrPath", "principalKey", "commandSummary")),
                "The installed live Read did not return the expected private window.")
        write = {"action": "write", "processId": process_id}
        negative = tool("relai_process", {**write, "input": "must not reach cat\n"})
        stop = tool("relai_process", {"action": "stop", "processId": process_id})
        process_root = state / "processes"
        before = sorted(p.name for p in process_root.iterdir())
        # A queued #73 can remain replayable after #104. Both negative
        # controls need one distinct transport signature, not its cached reply.
        denied_start = tool("relai_process", {**start_tool["arguments"], "startupWaitMs": 601})
        call(498, "tools/call", denied_start, admitted=False)
        call(368, "tools/call", stop, admitted=False)
        call(238, "tools/call", negative, admitted=False)
        if WITHHELD_OBSERVER_ORIGIN is not None:
            with withheld_deb_owner(node_pid, owner):
                call(499, "tools/call", denied_start, refusal="process-start")
                call(239, "tools/call", negative, refusal="process-write")
                call(369, "tools/call", stop, refusal="process-stop")
        require(sorted(p.name for p in process_root.iterdir()) == before,
                "A denied or withheld Start created a guest.")
        # Exercise explicit, taskless recovery and then Work-inferred scope.
        # Each distinct input is submitted once, never retried after an ack.
        appended = ""
        for number, scope, text in ((230, {"workspace": PROJECT_ALIAS}, "managed λ\n"),
                                    (231, {"work_id": work}, "second managed line\n")):
            params = {"name": "relai_process", "arguments": {**write, **scope, "input": text}}
            result = call(number, "tools/call", params, canonical=True)["structuredContent"]
            require(result.get("ok") is True and result.get("processId") == process_id
                    and result.get("status") == "running" and result.get("acceptedBytes") == len(text.encode())
                    and not any(key in result for key in ("input", "revision", "principalKey", "handle", "resized")),
                    "The admitted Process Write did not acknowledge the exact requested bytes.")
            appended += text
        # Guest consumption is asynchronous; wait only for the disposable
        # manager log length. Verify contents through the real Read owner.
        expected_size = len((payload + appended).encode())
        log = state / "processes" / process_id / "stdout.log"
        deadline = time.monotonic() + 5
        while log.stat().st_size < expected_size and time.monotonic() < deadline:
            time.sleep(0.01)
        after = call(232, "tools/call", tool("relai_process", {
            **args, "stdoutOffset": len(payload),
        }), canonical=True)["structuredContent"]
        require(after.get("status") == "running" and after.get("stdout", {}).get("text") == appended
                and after["stdout"].get("totalBytes") == expected_size,
                "Live Process Write delivered unexpected, missing or repeated bytes.")
        payload += appended
    finally:
        stopped = call(360, "tools/call", {"name": "relai_process", "arguments": {
            "action": "stop", "processId": process_id, "work_id": work, "graceMs": 1000,
        }}, canonical=True)["structuredContent"]
        require(stopped.get("status") == "stopped" and stopped.get("terminationConfirmed") is True
                and stopped.get("duplicate") is False and "canArchiveRecovery" not in stopped,
                "The installed fixture guest was not stopped and reaped.")
    duplicate = call(361, "tools/call", stop, canonical=True)["structuredContent"]
    require(duplicate.get("duplicate") is True, "A repeated Process Stop did not confirm the existing outcome.")
    for result in (stopped, duplicate):
        require(result.get("processId") == process_id and result.get("status") == "stopped"
                and result.get("workspace") == PROJECT_ALIAS and result.get("workSessionId") == work
                and result.get("terminationConfirmed") is True and result.get("stdoutBytes") == expected_size
                and result.get("stdoutTail") == payload and result.get("stderrTail") == ""
                and result.get("metadataRevision") == stopped.get("metadataRevision")
                and not any(k in result for k in ("principalKey", "stdoutPath", "handle", "canArchiveRecovery")),
                "Installed Process Stop lost final identity, retained output or its exact completion evidence.")
    read_tail = {"name": "relai_process", "arguments": {
        **args, "work_id": work, "stdoutOffset": 1000, "metadataRevision": live["metadataRevision"]}}
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(76, "tools/call", read_tail, refusal="process-read")
    tail = call(75, "tools/call", read_tail, canonical=True)["structuredContent"]
    out = tail.get("stdout", {})
    require(tail.get("status") == "stopped" and tail.get("workspace") == PROJECT_ALIAS
            and tail.get("processId") == process_id and tail.get("metadataRevision") == stopped.get("metadataRevision")
            and tail.get("metadataRevision") != live["metadataRevision"] and out.get("text") == payload[1000:]
            and out.get("nextOffset") == expected_size and out.get("truncated") is False,
            "Installed Work-inferred Read lost the stopped process or its retained output.")
    delta = call(78, "tools/call", tool("relai_process", {
        **args, "metadataRevision": tail["metadataRevision"], "stdoutOffset": expected_size,
    }), canonical=True)["structuredContent"]
    require(delta.get("processId") == process_id and delta.get("status") == "stopped" and "label" not in delta
            and "metadataRevision" not in delta and delta.get("stdout", {}).get("text") == ""
            and delta.get("stdout", {}).get("nextOffset") == expected_size,
            "Installed Process Read lost the compact EOF contract.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_PROCESS_READ_OWNER_LOSS=same-app authenticated denied restored", flush=True)
        print("RELAI_INSTALLED_DEB_PROCESS_WRITE_OWNER_LOSS=same-app authenticated denied restored", flush=True)
        print("RELAI_INSTALLED_DEB_PROCESS_START_OWNER_LOSS=same-app authenticated denied unchanged restored", flush=True)
        print("RELAI_INSTALLED_DEB_PROCESS_STOP_OWNER_LOSS=same-app authenticated denied unchanged restored", flush=True)
    return pending


def stopped_deb_goal(call, mode):
    # The ordinary issuer runs only in this disposable, credentials-free
    # profile. Stop immediately. No account, remote conversation or DB seed.
    scope = {"workspace": PROJECT_ALIAS} if mode == "loop" else {}
    number = 114 if scope else 112
    objective = f"Observe the stopped installed {mode} fixture."
    begin = call(number, "tools/call", {"name": "relai_work", "arguments": {
        **scope, "action": "begin", "mode": mode, "strategy": "fixed", "bootstrap": "none",
        "title": f"Installed {mode} status fixture", "objective": objective,
        "steps": [{"title": "Observe only", "status": "pending"}],
    }}, canonical=True)["structuredContent"]
    work = begin.get("work_id")
    params = {"mode": mode, "work_id": work}
    stopped = call(241 if scope else 240, "tools/call", {"name": "relai_work", "arguments": {
        **params, "action": "goal_stop",
    }}, canonical=True)["structuredContent"]
    require(begin.get("workspace") == scope.get("workspace") and work and stopped.get("work_id") == work
            and stopped.get("goalActive") is False and stopped.get("state") == "stopped"
            and stopped.get("objective") == objective and stopped.get("revision") == 2
            and stopped.get("ok") is True and stopped.get("mode") == mode
            and not any(key in stopped for key in ("owner", "principalFingerprint", "historyRevision", "binding",
                                                     "pendingPrompt", "lease", "pairingMarker", "dispatchReceipt",
                                                     "nextAction", "goalMutation", "fence", "authRequired", "nextAttemptAt")),
            "The installed disposable Goal Status issuer did not stop cleanly.")
    return {"name": "relai_work", "arguments": {**params, "action": "goal_status"}}, stopped


def prove_selected_deb_goal_status(call, projectless):
    for number, (params, stopped) in [(110, projectless), (111, stopped_deb_goal(call, "loop"))]:
        goal = call(number, "tools/call", params, canonical=True)["structuredContent"]
        require(goal.get("ok") is True and goal.get("work_id") == params["arguments"]["work_id"]
                and goal.get("mode") == params["arguments"]["mode"] and goal.get("strategy") == "fixed"
                and all(goal.get(key) == stopped.get(key) for key in (
                    "goalActive", "state", "revision", "objective", "modeAcknowledgement", "chatLink", "brief",
                    "successCriteria", "objectiveAchieved", "evaluatorState", "lastDecision", "iterationCount",
                    "helperFailureCount", "noProgressCount", "conversationId", "continuationCount", "retryCount", "maxRetries"))
                and not any(key in goal for key in ("owner", "principalFingerprint", "historyRevision", "binding",
                                                     "pendingPrompt", "lease", "pairingMarker", "dispatchReceipt")),
                "The installed Goal Status changed the stopped public observation or exposed private state.")
        # Only disposable, credentials-free Goals. No browser, account,
        # remote chat or continuation. Update cannot activate an existing Goal.
        request = {"action": "goal_resume", "work_id": goal["work_id"]}
        if number == 110:
            request["mode"] = goal["mode"]
        resumed = call(number + 170, "tools/call", {"name": "relai_work", "arguments": request},
                       canonical=True)["structuredContent"]
        require(resumed.get("ok") is True and resumed.get("work_id") == goal["work_id"]
                and resumed.get("mode") == goal["mode"] and resumed.get("objective") == goal["objective"]
                and resumed.get("state") == "monitoring" and resumed.get("goalActive") is True
                and resumed.get("revision") == goal["revision"] + 1
                and resumed.get("objectiveAchieved") is False
                and all(resumed.get(key) == 0 for key in ("helperFailureCount", "noProgressCount", "retryCount"))
                and not any(key in resumed for key in ("owner", "principalFingerprint", "historyRevision", "binding",
                                                        "pendingPrompt", "lease", "dispatchReceipt", "goalMutation", "fence")),
                "Goal Resume did not reactivate exactly the authorized stopped controller.")
        revised = "Revised installed "+goal["mode"]+" scope."
        observed = call(number + 190, "tools/call", {"name": "relai_work", "arguments": {
            "action": "goal_update", "work_id": goal["work_id"], "objective": revised,
            "successCriteria": [" Inspect only "],
        }}, canonical=True)["structuredContent"]
        require(observed.get("work_id") == goal["work_id"] and observed.get("goalActive") is True
                and observed.get("mode") == goal["mode"] and observed.get("objective") == revised
                and observed.get("successCriteria") == ["Inspect only"]
                and observed.get("state") == "monitoring" and observed.get("revision") == resumed["revision"] + 1,
                "Goal Update did not change the scope of the committed Resume revision.")
    # Creation is different from editing a live controller. Begin a normal
    # disposable Work, then activate it through the same authenticated route.
    normal = call(302, "tools/call", {"name": "relai_work", "arguments": {
        "workspace": PROJECT_ALIAS, "action": "begin", "mode": "normal", "bootstrap": "none",
        "title": "Normal Work activation", "steps": [{"title": "Scope fixture", "status": "pending"}],
    }}, canonical=True)["structuredContent"]
    brief = "bounded " * 250
    activated = call(303, "tools/call", {"name": "relai_work", "arguments": {
        "action": "goal_update", "work_id": normal["work_id"], "mode": "loop",
        "objective": "Enable inert loop", "brief": brief,
    }}, canonical=True)["structuredContent"]
    require(normal.get("workspace") == PROJECT_ALIAS and activated.get("work_id") == normal["work_id"]
            and activated.get("goalActive") is True and activated.get("state") == "linking"
            and activated.get("mode") == "loop" and activated.get("strategy") == "adaptive"
            and activated.get("objective") == "Enable inert loop" and activated.get("brief") == brief
            and activated.get("revision") == 1 and not any(key in activated for key in (
                "owner", "principalFingerprint", "historyRevision", "binding", "pendingPrompt", "lease",
                "dispatchReceipt", "goalMutation", "fence")),
            "Goal Update did not activate the admitted normal Work exactly once.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_GOAL_RESUME_OWNER_LOSS=same-app authenticated denied unchanged restored", flush=True)
        print("RELAI_INSTALLED_DEB_GOAL_UPDATE_OWNER_LOSS=same-app authenticated denied unchanged restored", flush=True)


def prove_selected_deb_goal_pause(call, node_pid, owner):
    # Real, disposable Work. No account, ChatGPT connection or synthetic
    # controller. Begin issues revision one. A separate canonical Stop
    # observes Pause's committed revision, not just its returned projection.
    for number, mode in ((190, "goal"), (191, "loop")):
        scope = {"workspace": PROJECT_ALIAS} if mode == "loop" else {}
        objective = f"Pause the installed {mode} controller."
        start = 192 if mode == "goal" else 194
        begin = call(start, "tools/call", {"name": "relai_work", "arguments": {
            **scope, "action": "begin", "mode": mode, "strategy": "fixed", "bootstrap": "none",
            "title": f"Installed {mode} pause fixture", "objective": objective,
            "steps": [{"title": "Pause only", "status": "pending"}],
        }}, canonical=True)["structuredContent"]
        work = begin.get("work_id")
        require(work and begin.get("workspace") == scope.get("workspace"), "Goal Pause issuer scope changed.")
        params = {"name": "relai_work", "arguments": {"action": "goal_pause", "work_id": work}}
        if mode == "goal":
            stop = {"name": "relai_work", "arguments": {"action": "goal_stop", "work_id": work}}
            call(198, "tools/call", params, admitted=False)
            call(248, "tools/call", stop, admitted=False)
            if WITHHELD_OBSERVER_ORIGIN is not None:
                with withheld_deb_owner(node_pid, owner):
                    call(199, "tools/call", params, refusal="goal-pause")
                    call(249, "tools/call", stop, refusal="goal-stop")
            params["arguments"]["mode"] = mode
        body = call(number, "tools/call", params, canonical=True)["structuredContent"]
        require(body.get("ok") is True and body.get("work_id") == work and body.get("mode") == mode
                and body.get("strategy") == "fixed" and body.get("objective") == objective
                and body.get("state") == "paused" and body.get("goalActive") is False and body.get("revision") == 2
                and body.get("chatLink", {}).get("state") == "inactive"
                and not any(key in body for key in ("owner", "principalFingerprint", "historyRevision", "binding",
                                                     "pendingPrompt", "lease", "pairingMarker", "dispatchReceipt",
                                                     "nextAction", "goalMutation", "fence")),
                "Goal Pause did not apply exactly one private, authorized controller transition.")
        stopped = call(242 if mode == "goal" else 243, "tools/call", {"name": "relai_work", "arguments": {
            "action": "goal_stop", "work_id": work, **({"mode": mode} if mode == "loop" else {}),
        }}, canonical=True)["structuredContent"]
        require(stopped.get("work_id") == work and stopped.get("state") == "stopped"
                and stopped.get("revision") == body["revision"] + 1 and stopped.get("goalActive") is False
                and stopped.get("ok") is True and stopped.get("mode") == mode
                and stopped.get("objective") == objective,
                "Goal Stop did not observe the committed Pause revision.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_GOAL_PAUSE_OWNER_LOSS=same-app authenticated denied unchanged restored", flush=True)
        print("RELAI_INSTALLED_DEB_GOAL_STOP_OWNER_LOSS=same-app authenticated denied unchanged restored", flush=True)


def push_uses_worktree_unit(request_id, method, params, *, canonical, admitted, refusal):
    if request_id != 490:
        return False
    args = params.get("arguments") if isinstance(params, dict) else None
    require(canonical and admitted and refusal is None and method == "tools/call"
            and isinstance(args, dict) and params.get("name") == "relai_publish" and args.get("action") == "push"
            and "branch" not in args,
            "Invalid authenticated Push worktree witness assignment.")
    return True


def commit_uses_worktree_unit(request_id, method, params, *, canonical, admitted, refusal):
    if request_id not in (480, 481):
        return False
    args = params.get("arguments") if isinstance(params, dict) else None
    require(canonical and admitted and refusal is None and method == "tools/call"
            and isinstance(args, dict) and params.get("name") == "relai_publish"
            and ((request_id == 480 and args.get("action") == "commit" and args.get("dryRun") is True)
                 or (request_id == 481 and "action" not in args and "dryRun" not in args)),
            "Invalid authenticated Commit worktree witness assignment.")
    return True


def draft_uses_worktree_unit(request_id, method, params, *, canonical, admitted, refusal):
    if request_id not in (330, 331):
        return False
    args = params.get("arguments") if isinstance(params, dict) else None
    require(canonical and admitted and refusal is None and method == "tools/call"
            and isinstance(args, dict) and params.get("name") == "relai_publish"
            and ((request_id == 330 and args == {
                    "workspace": PROJECT_ALIAS, "action": "draft_pr", "base": "HEAD~1", "head": "HEAD",
                 }) or (request_id == 331 and set(args) == {"work_id", "base", "title", "body"}
                        and isinstance(args["work_id"], str) and bool(args["work_id"].strip())
                        and args["base"] == "HEAD~1" and args["title"] == "  Local draft  "
                        and args["body"] == "  Local text only.  ")),
            "Invalid authenticated Draft PR worktree witness assignment.")
    return True


def unified_edit_uses_worktree_unit(request_id, method, params, *, canonical, admitted, refusal):
    if request_id != 485:
        return False
    args = params.get("arguments") if isinstance(params, dict) else None
    require(canonical and admitted and refusal is None and method == "tools/call"
            and isinstance(args, dict) and params.get("name") == "relai_edit"
            and set(args) == {"workspace", "work_id", "updateText", "runChecks", "returnDiff"}
            and args["workspace"] == PROJECT_ALIAS and isinstance(args["work_id"], str) and bool(args["work_id"].strip())
            and args["updateText"] == COMMIT_FIXTURE_UNIFIED_PATCH
            and args["runChecks"] is False and args["returnDiff"] is False,
            "Invalid authenticated unified Edit worktree witness assignment.")
    return True


def require_action_unit_witness(observed, units, canonical, message, *, unit_count=1, commit_probe=None):
    units_pids = {pid for pid, _ in units}
    overlap = bool(units_pids & {pid for pid, _ in observed})
    expected = unit_count if canonical else 0
    if list(units.values()) == [True] * expected and len(units_pids) == len(units) and not overlap:
        return
    if commit_probe is not None:
        probe, status, response = commit_probe
        if probe in (480, 481):
            # Failure evidence only; report no PID, argv, path, or reply bytes.
            count = lambda n: str(n) if n <= 12 else "13+"
            message += (f" (probe={probe}, expected={expected}, observed={count(len(units))},"
                        f" verified={count(sum(v is True for v in units.values()))},"
                        f" duplicate={str(len(units_pids) != len(units)).lower()},"
                        f" overlap={str(overlap).lower()},"
                        f" response={action_child_reply_shape(status, response, probe)})")
    raise RuntimeError(message)


def validation_uses_check_unit(params):
    # Mirror the catalog's two process-backed actions, not a second router.
    # Omitted action + nonempty route is HTTP. All other omitted-action
    # fixtures infer Diagnostics (e.g. #98 command) or default to Checks.
    if not isinstance(params, dict) or params.get("name") != "relai_validate":
        return False
    args = params.get("arguments")
    if not isinstance(args, dict):
        return False
    action = args.get("action", "")
    if not isinstance(action, str):
        return False
    if action.strip():
        return action.strip() in ("checks", "diagnostics")
    route = args.get("route", "")
    return isinstance(route, str) and not route.strip()


def prove_selected_deb_stop(call, tool, work, node_pid):
    # This bounded producer is deliberately cancelled: Exec's observedOutcome
    # never emits a successful dispatch for it. Still require the measured,
    # immutable Exec owner and its exact live child before requesting the stop.
    started = time.monotonic()
    owner = {}
    live = call(252, "tools/call", tool("relai_exec", {
        "work_id": work, "executable": "/usr/bin/sleep", "argv": ["15"],
    }), canonical=True, finite_owner=owner)["structuredContent"]
    operation = live.get("operationId", "")
    require(live.get("ok") is True and live.get("status") == "running"
            and re.fullmatch(r"fallback_[A-Za-z0-9_-]{20,160}", operation) and list(owner.values()) == [True],
            "The finite Work Stop producer was not running under the observed Exec owner.")
    controller, stamp = key = next(iter(owner))
    children = direct_children(controller)
    require(len(children) == 1 and process_identity(controller) == (node_pid, stamp),
            "The Work Stop producer changed before the targeted request.")
    guest = int(next(iter(children)))
    require(process_identity(guest)[0] == controller and os.path.samefile(f"/proc/{guest}/exe", "/usr/bin/sleep")
            and Path(f"/proc/{guest}/cmdline").read_bytes().rstrip(b"\0").split(b"\0")[1:] == [b"15"],
            "Work Stop must target only the verified finite fixture.")
    stopped = call(250, "tools/call", tool("relai_work", {
        "action": "stop", "work_id": work, "operationId": operation,
    }), canonical=True, pending_exec=key)["structuredContent"]
    require(stopped.get("ok") is True and stopped.get("work_id") == work and stopped.get("operationId") == operation
            and stopped.get("status") in ("planning", "running") and stopped.get("duplicate") is False
            and stopped.get("stoppedOperationIds") == [operation] and stopped.get("stoppedOperationCount") == 1
            and stopped.get("message") == "Stop requested for 1 running operation.",
            "The Work Stop target did not match its authenticated operation.")
    # The deadline precedes natural completion; never signal either PID.
    while time.monotonic() < started + 10:
        if not Path(f"/proc/{controller}").exists() and not Path(f"/proc/{guest}").exists():
            break
        time.sleep(0.01)
    else:
        raise RuntimeError("Work Stop did not drain the exact guest and controller.")
    empty = call(251, "tools/call", tool("relai_work", {
        "action": "stop", "work_id": work,
    }), canonical=True)["structuredContent"]
    require(empty.get("ok") is True and empty.get("work_id") == work and empty.get("duplicate") is True
            and empty.get("status") in ("planning", "running") and empty.get("stoppedOperationCount") == 0
            and "operationId" not in empty and "stoppedOperationIds" not in empty
            and empty.get("message") == "No matching running task operation needed to be stopped."
            and not any(k in row for row in (stopped, empty)
                        for k in ("cancelled", "owner", "epoch", "stopRequest", "stopReceipt")),
            "Work Stop closed its Work, leaked a receipt, or replayed a finished operation.")


def prove_selected_deb_cancel(call, tool, state):
    # Issue this own disposable task only after the history cursor and all
    # active-Work observations. Never point cancellation at pre-existing work.
    started = call(322, "tools/call", tool("relai_work", {
        "action": "begin", "mode": "normal", "bootstrap": "none",
        "title": "Installed cancellation", "objective": "Verify exact terminal Work custody.",
        "steps": [{"id": "cancel", "title": "Verify a single cancellation", "status": "pending"}],
    }), canonical=True)["structuredContent"]
    task = started.get("work_id")
    require(started.get("ok") is True and re.fullmatch(r"[0-9a-f-]{36}", task or "")
            and started.get("workspace") == PROJECT_ALIAS, "Work Cancel did not obtain an owned temporary task.")
    reason = "Finish this exact temporary Work."
    args = {"action": "cancel", "work_id": task, "reason": reason}
    initial = call(320, "tools/call", tool("relai_work", args), canonical=True)["structuredContent"]
    require(initial.get("ok") is True and initial.get("work_id") == task and initial.get("status") == "cancelled"
            and initial.get("duplicate") is False and initial.get("terminalReason") == reason
            and initial.get("cancelledAt") and initial["cancelledAt"] == initial.get("endedAt"),
            "Work Cancel did not close the temporary task.")

    def terminal_snapshot():
        # The immediate controller response uses live milliseconds. Its
        # ordinary commit audit can publish a later ISO stamp. The duplicate
        # must preserve that exact stored instant, not a tolerance window.
        uri = (state / "durable-state.sqlite").as_uri() + "?mode=ro"
        with closing(sqlite3.connect(uri, uri=True, timeout=1)) as db:
            row = db.execute(
                "SELECT payload,updated_at_ms,"
                "(SELECT value FROM state_meta WHERE key='task_history_read_authority_v1:'||h.id),"
                "(SELECT value FROM state_meta WHERE key='task_history_read_pending_v1:'||h.id) "
                "FROM task_history h WHERE h.id=?", (task,)).fetchone()
        require(row and row[3] is None and row[2] == f"v1:{row[1]}:{hashlib.sha256(row[0].encode()).hexdigest()}",
                "Work Cancel did not settle its own sealed task.")
        saved = json.loads(row[0])
        require(saved.get("id") == task and saved.get("workspace") == PROJECT_ALIAS
                and saved.get("status") == "cancelled" and saved.get("activeCalls") == 0
                and saved.get("terminalReason") == reason and saved.get("endReason") == "explicit_cancellation"
                and saved.get("cancelledAt") and saved["cancelledAt"] == saved.get("endedAt"),
                "Work Cancel left inconsistent terminal facts.")
        return saved["endedAt"], saved.get("durationMs"), saved.get("plan")

    committed = terminal_snapshot()
    # Only a known terminal success may be followed by the duplicate.
    duplicate = call(321, "tools/call", tool("relai_work", {
        **args, "reason": "This cannot replace the original cancellation reason.",
    }), canonical=True)["structuredContent"]
    require(duplicate.get("ok") is True and duplicate.get("duplicate") is True
            and duplicate.get("endReason") == "explicit_cancellation" and "processCleanup" not in duplicate
            and all(duplicate.get(key) == initial[key] for key in ("work_id", "status", "terminalReason"))
            and duplicate.get("endedAt") == duplicate.get("cancelledAt") == committed[0]
            and terminal_snapshot() == committed
            and not any(k in row for row in (initial, duplicate)
                        for k in ("owner", "epoch", "stopRequest", "stopReceipt", "principalFingerprint")),
            "Work Cancel duplicate altered terminal custody or replayed cleanup.")


def prove_selected_deb_begin(call, node_pid, owner, state):
    # The real issuer, not a database seed. Validate one new sealed row
    # only in the disposable app's own profile; never print identities.
    title = "Installed Begin restoration"
    args = {"name": "relai_work", "arguments": {"action": "begin", "mode": "normal",
            "bootstrap": "none", "title": title}}
    uri = (state / "durable-state.sqlite").as_uri() + "?mode=ro"

    def reservations():
        with closing(sqlite3.connect(uri, uri=True, timeout=1)) as db:
            return set(db.execute("SELECT id FROM task_history UNION ALL SELECT key FROM state_meta "
                                  "WHERE key GLOB 'task_history_read_pending_v1:*'"))

    before = reservations()
    call(448, "tools/call", args, admitted=False)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(449, "tools/call", args, refusal="work-begin")
    require(reservations() == before, "A denied Begin created a Work or left a pending reservation.")
    body = call(440, "tools/call", args, canonical=True)["structuredContent"]
    task = body.get("work_id")
    require(body.get("ok") is True and re.fullmatch(r"[0-9a-f-]{36}", task or "")
            and body.get("status") == "planning" and "workspace" not in body
            and not any(name in body for name in ("epoch", "owner", "seed", "reuse", "dispatchReceipt"))
            and reservations() == before | {(task,)} and (task,) not in before,
            "Restored Begin did not create exactly one projectless Work.")
    with closing(sqlite3.connect(uri, uri=True, timeout=1)) as db:
        row = db.execute(
            "SELECT payload,updated_at_ms,(SELECT value FROM state_meta "
            "WHERE key='task_history_read_authority_v1:'||h.id) FROM task_history h WHERE h.id=?", (task,)).fetchone()
    require(row and row[2] == f"v1:{row[1]}:{hashlib.sha256(row[0].encode()).hexdigest()}",
            "Begin did not seal its own task before disclosing it.")
    saved = json.loads(row[0])
    require(saved.get("id") == task and not saved.get("workspace") and saved.get("status") == "planning"
            and saved.get("principalFingerprint") and saved.get("plan") == {"revision": 1, "steps": [
                {"id": "goal", "title": title, "status": "in_progress"}]},
            "Begin did not publish the exact owner and initial plan.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_BEGIN_OWNER_LOSS=same-app authenticated denied unchanged restored", flush=True)


def require_installed_work_complete_result(result):
    # The authenticated call already proved the pinned child, HTTP status,
    # and RPC identity. Classify this remaining gate without logging any
    # reply data, private Work state, path, or underlying error message.
    message = "The selected installed relai_work request 354 did not complete under normal profile rules."
    require(isinstance(result, dict), message + " (shape=malformed-result)")
    if not result.get("isError"):
        return
    body = result.get("structuredContent")
    require(isinstance(body, dict), message + " (shape=missing-error-body)")
    code = body.get("errorCode")
    allowed = (
        "AUTHORIZATION_DENIED", "EXECUTION_ABORTED", "ERR_SQLITE_ERROR", "GOAL_STATE_CHANGED",
        "INVALID_TASK_STATE", "NATIVE_ACTION_UNAVAILABLE", "NATIVE_WORK_FINISH_UNAVAILABLE",
        "PROCESS_CLEANUP_INCOMPLETE", "PROCESS_SESSION_MISMATCH", "SQLITE_BUSY",
        "SYNCHRONOUS_EXECUTION_TIMEOUT", "TASK_COMPLETION_IN_PROGRESS", "TASK_HISTORY_UNAVAILABLE",
        "TASK_INTEGRITY_PERSISTENCE_FAILED", "TASK_PLAN_BLOCKED", "TOOL_EXECUTION_FAILED",
        "TRANSPORT_INTERRUPTED", "WORK_FINISH_OUTCOME_UNKNOWN",
    )
    code = code if isinstance(code, str) and code in allowed else "unknown"
    require(False, message + f" (shape=tool-error, code={code})")


def prove_selected_deb_completion(call, node_pid, owner):
    # The general tool() helper injects PROJECT_ALIAS. Only the Loop Begin
    # chooses a project; Finish and Complete use the authenticated Work ID.
    def request(arguments):
        return {"name": "relai_work", "arguments": arguments}

    # Only disposable Work. No external account or running monitor is needed.
    plain = call(350, "tools/call", request({
        "action": "begin", "mode": "normal", "bootstrap": "none", "title": "Ordinary Finish issuer"
    }), canonical=True)["structuredContent"]
    require(plain.get("ok") is True and plain.get("work_id") and "workspace" not in plain,
            "The Finish issuer must be projectless.")

    def close(number, payload):
        body = call(number, "tools/call", payload, canonical=True)["structuredContent"]
        require(body.get("ok") is True and body.get("work_id") == payload["arguments"]["work_id"]
                and not any(key in body for key in ("finishRequest", "finishFacts", "workPhase", "owner",
                                                      "principalFingerprint", "epoch", "dispatchReceipt")),
                "The installed Work closure returned private state or another Work.")
        return body

    ended = close(351, request({
        "action": "finish", "work_id": plain["work_id"], "summary": "Ordinary completion",
    }))
    require(ended.get("completionKnown") is True and ended.get("completionSource") == "relai_work:finish"
            and ended.get("duplicate") is False and ended.get("endReason") == "explicit_completion",
            "Ordinary Finish did not close the exact projectless issuer.")
    loop = call(352, "tools/call", request({
        "action": "begin", "mode": "loop", "strategy": "fixed", "workspace": PROJECT_ALIAS, "bootstrap": "none",
        "title": "Loop completion issuer", "objective": "Close only on explicit Complete.",
        "steps": [{"title": "Observe once", "status": "pending"}],
    }), canonical=True)["structuredContent"]
    work = loop.get("work_id")
    require(work and work != plain["work_id"] and loop.get("workspace") == PROJECT_ALIAS,
            "Work Complete did not receive its own scoped Loop.")
    finish = request({"action": "finish", "work_id": work, "summary": "Record one iteration"})
    complete = request({"action": "complete", "work_id": work, "summary": "Complete the fixture"})
    call(356, "tools/call", finish, admitted=False)
    call(357, "tools/call", complete, admitted=False)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(358, "tools/call", finish, refusal="work-finish")
            call(359, "tools/call", complete, refusal="work-complete")
    iteration = close(353, finish)
    require(iteration.get("completionKnown") is False and iteration.get("completionSource") == "relai_work:finish"
            and iteration.get("iterationCompleted") is True and iteration.get("iterationCount") == 1
            and iteration.get("endReason") == "loop_iteration",
            "A missing owner changed the Loop or Finish closed instead of recording one iteration.")
    closed = close(354, complete)
    require(closed.get("completionKnown") is True and closed.get("completionSource") == "relai_work:complete"
            and closed.get("duplicate") is False and closed.get("endReason") == "explicit_completion",
            "Explicit Work Complete did not close the live Loop.")
    duplicate = close(355, request({"action": "complete", "work_id": work, "summary": "No second close"}))
    require(duplicate.get("completionKnown") is True and duplicate.get("duplicate") is True
            and closed.get("summary") and duplicate.get("summary") == closed["summary"],
            "Duplicate Work Complete overwrote an existing summary or closed twice.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_WORK_FINISH_OWNER_LOSS=same-app authenticated denied unchanged restored", flush=True)
        print("RELAI_INSTALLED_DEB_WORK_COMPLETE_OWNER_LOSS=same-app authenticated denied unchanged restored", flush=True)


@contextmanager
def disposable_computer_stop_policy(state, project):
    # Only the seeded private upgrade/fresh fixture. Retain the original
    # inode: the saved-profile verifier checks identity as well as bytes.
    home = state.parent
    fresh = home.name.startswith("relai-ci-installed-") and project == home / "isolated-project"
    saved = (home.name == "home" and home.parent.name.startswith("relai-linux-deb-proof-")
             and project == home.parent / "saved-project")
    file = state / "config.json"
    info = file.lstat()
    require((fresh or saved) and state == home / ".rel-ai-mcp" and home != Path.home()
            and file.resolve(strict=True) == file and project.resolve(strict=True) == project
            and stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.geteuid()
            and stat.S_IMODE(info.st_mode) == 0o600,
            "Computer Stop requires a disposable installed fixture.")
    original = file.read_bytes()
    config = json.loads(original)
    require(config == {"version": 7, "workspaces": {PROJECT_ALIAS: {"path": str(project)}}, **(
                {"projectAccess": {"directFilesystem": True}} if fresh else
                {"stateDir": str(state), "telemetry": {"usageReportingEnabled": False,
                                                      "diagnosticsEnabled": False, "endpoint": ""}})},
            "Computer Stop requires the unmodified synthetic profile.")
    with tempfile.TemporaryDirectory(dir=home) as staging:
        backup, temporary = Path(staging) / "original", Path(staging) / "enabled"
        config["computerControl"] = {"enabled": True, "approvedApps": []}
        temporary.write_bytes(json.dumps(config).encode())
        temporary.chmod(0o600)
        os.link(file, backup)
        try:
            os.replace(temporary, file)
            time.sleep(0.3)  # One config cache interval; never retry Stop.
            yield
        finally:
            os.replace(backup, file)
            require(os.path.samestat(info, file.lstat()) and file.read_bytes() == original,
                    "Computer Stop did not restore the exact synthetic profile.")
            time.sleep(0.3)


def prove_selected_deb_computer_stop(call, tool, project, state, node_pid, owner):
    params = tool("relai_computer", {"action": "stop"})
    with disposable_computer_stop_policy(state, project):
        call(518, "tools/call", params, admitted=False)
        if WITHHELD_OBSERVER_ORIGIN is not None:
            with withheld_deb_owner(node_pid, owner):
                call(519, "tools/call", params, refusal="computer-stop")
        body = call(510, "tools/call", params, canonical=True)["structuredContent"]
        require(body.get("ok") is True and body.get("action") == "stop"
                and body.get("workspace") == PROJECT_ALIAS and body.get("platform") == "linux"
                and body.get("executed") is True and body.get("controlling") is False and body.get("released") is False
                and not any(key in body for key in ("message", "lockedBy", "image", "observationId", "approvedApps",
                                                     "clear", "cancel", "active", "slot", "ordinal")),
                "Computer Stop did not retire the absent session without a device interaction.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_COMPUTER_STOP_OWNER_LOSS=same-app authenticated denied restored", flush=True)


def prove_selected_deb_computer_displays(call, tool, state, node_pid, owner, work, app, *, request_ids):
    """Called after the shipped DEB's existing private Xvfb/cookie setup.

    Join direct Displays, nested Displays with its Batch owner, and the
    Batch-only stop-on-failure proof against separate exact child PIDs. All
    invoke between the existing same-Work approval and revocation (no
    additional Computer approval row and no authority from config data).
    """
    positive_direct, positive_batch, bad_bearer, no_app, withheld_direct, withheld_batch, blocked_batch = request_ids
    require_disposable_ci()
    # The Tabs fixture stages this single Xvfb cookie at the disposable HOME
    # because the installed app supervisor inherits DISPLAY, not XAUTHORITY.
    home = state.parent
    cookie = home / ".Xauthority"
    display = os.environ.get("DISPLAY", "")
    info = cookie.lstat()
    require(home != Path.home() and re.fullmatch(r":[0-9]{1,5}(?:\.0)?", display) is not None
            and cookie.resolve(strict=True) == cookie and stat.S_ISREG(info.st_mode)
            and info.st_nlink == 1 and info.st_uid == os.geteuid()
            and stat.S_IMODE(info.st_mode) == 0o600 and 0 < info.st_size <= 4096,
            "Computer Displays requires the existing disposable Xvfb authority.")
    try:
        observed = subprocess.run(["/usr/bin/xrandr", "--current"],
            cwd=home, env={"HOME": str(home), "DISPLAY": display, "PATH": "/usr/bin:/bin", "LC_ALL": "C"},
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=3, check=False)
    except (OSError, subprocess.TimeoutExpired):
        raise RuntimeError("The isolated Computer Displays proof requires /usr/bin/xrandr.") from None
    require(observed.returncode == 0 and 0 < len(observed.stdout) <= 1024 * 1024,
            "The fixture display returned no bounded Xrandr output.")
    expected = [{"id": name, "name": name, "primary": bool(primary), "coordinateSpace": "display-local-pixels"}
                for name, primary in re.findall(r"^(\S+) connected (primary )?[0-9]+x[0-9]+[+-][0-9]+[+-][0-9]+(?: |$)",
                                                observed.stdout.decode("utf-8"), re.M)]
    require(expected, "The isolated Computer Displays proof has no active output.")
    direct = tool("relai_computer", {"action": "displays", "work_id": work})
    batch = tool("relai_computer", {"action": "batch", "work_id": work, "app": app, "actions": [{"action": "displays"}]})
    unapproved = tool("relai_computer", {**batch["arguments"], "app": "fixture unrelated catalogue"})

    def validate(value):
        require(value.get("ok") is True and value.get("workspace") == PROJECT_ALIAS and value.get("action") == "displays"
                and value.get("platform") == "linux" and value.get("engine") == "@midscene/computer"
                and value.get("count") == len(expected) and value.get("displays") == expected
                and not {"executed", "image", "pixels", "xauthority", "display"}.intersection(value),
                "The installed Computer display projection did not match the admitted private framebuffer.")

    call(bad_bearer, "tools/call", direct, admitted=False)
    call(no_app, "tools/call", unapproved, refusal="computer-displays-unapproved")
    validate(call(positive_direct, "tools/call", direct, canonical=True)["structuredContent"])
    body = call(positive_batch, "tools/call", batch, canonical=True)["structuredContent"]
    require(body.get("action") == "batch" and body.get("executed") is True and body.get("failed") is False
            and body.get("count") == 1 and isinstance(body.get("results"), list) and len(body["results"]) == 1,
            "Computer Batch did not retain its single approved Displays step.")
    validate(body["results"][0])
    blocked = tool("relai_computer", {**batch["arguments"], "actions": [{"action": "stop"}, {"action": "displays"}]})
    body = call(blocked_batch, "tools/call", blocked, canonical=True)["structuredContent"]
    rows = body.get("results")
    require(body.get("action") == "batch" and body.get("executed") is False and body.get("failed") is True
            and body.get("count") == 2 and isinstance(rows, list) and len(rows) == 2
            and rows[0].get("action") == "stop" and rows[0].get("ok") is False and rows[0].get("executed") is False
            and rows[0].get("error") == "batch does not support nested 'stop' actions." and "released" not in rows[0]
            and rows[1].get("action") == "displays" and rows[1].get("ok") is False and rows[1].get("executed") is False
            and rows[1].get("skipped") is True and "displays" not in rows[1],
            "Batch ran a prohibited control or disclosed a skipped display.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            call(withheld_direct, "tools/call", direct, refusal="computer-displays")
            call(withheld_batch, "tools/call", batch, refusal="computer-batch")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_DISPLAYS_OWNER_LOSS=same-app direct-and-batch denied no-metadata", flush=True)


def prove_selected_deb_computer_approve(call, tool, project, state, node_pid, owner, *, displays_work=None):
    # No native input or app target. This generated name is never persisted
    # as an approval or included in the evidence.
    suffix = secrets.token_hex(16)
    label = "RelAI   Inert " + suffix
    normalized = "relai inert " + suffix
    work_scope = {"work_id": displays_work} if displays_work else {}
    params = tool("relai_computer", {"action": "approve_app", "app": label, **work_scope})
    with disposable_computer_stop_policy(state, project):
        call(532, "tools/call", params, admitted=False)
        if WITHHELD_OBSERVER_ORIGIN is not None:
            with withheld_deb_owner(node_pid, owner):
                call(534, "tools/call", params, refusal="computer-approve-app")
        data = call(530, "tools/call", params, canonical=True)["structuredContent"]
        require({key: value for key, value in data.items() if key != "timeline"} == {"ok": True, "workspace": PROJECT_ALIAS, "action": "approve_app",
                         "platform": "linux", "app": normalized, "approved": True,
                         "tier": "full", "approvedApps": [normalized]},
                "Installed approval did not return the one inert session member.")
        if displays_work:
            prove_selected_deb_computer_displays(call, tool, state, node_pid, owner, displays_work, normalized,
                                                 request_ids=(660, 661, 662, 663, 664, 665, 780))
        # Deny these exact inputs while the same session member is live.
        # Restoring custody allows the existing cleanup request, once.
        cleanup = tool("relai_computer", {"action": "revoke_app", "app": label, **work_scope})
        call(533, "tools/call", cleanup, admitted=False)
        if WITHHELD_OBSERVER_ORIGIN is not None:
            with withheld_deb_owner(node_pid, owner):
                call(535, "tools/call", cleanup, refusal="computer-revoke-app")
        removed = call(536, "tools/call", cleanup, canonical=True)["structuredContent"]
        require({key: value for key, value in removed.items() if key != "timeline"} == {"ok": True, "workspace": PROJECT_ALIAS, "action": "revoke_app",
                            "platform": "linux", "app": normalized, "approved": False},
                "Installed revoke did not clear the same session.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_COMPUTER_APPROVE_APP_OWNER_LOSS=same-app authenticated denied restored", flush=True)
        print("RELAI_INSTALLED_DEB_COMPUTER_REVOKE_APP_OWNER_LOSS=same-app authenticated denied restored", flush=True)



def ui_browser_profile_refusal(node_pid, ident, args, dirs, read_identity, *, timeout_sample):
    # These fixed labels identify the first failed existing ownership check.
    # Never include an argv value, path, PID or error representation.
    if ident[0] != node_pid:
        return "parent"
    if b"--headless" not in args:
        return "headless"
    if b"--remote-debugging-pipe" not in args:
        return "debug-pipe"
    if len(dirs) != 1:
        return "profile-arity"
    profile = dirs[0]
    if not profile.is_dir():
        return "profile-directory"
    resolved = profile.resolve(strict=True)
    if resolved != profile:
        # Supplemental failure detail only, not permission to use an alias.
        if not timeout_sample and ui_browser_profile_root_alias(profile, resolved):
            return "profile-root-alias"
        return "profile-canonical"
    if profile.parent not in (Path(tempfile.gettempdir()).resolve(), Path("/tmp")):
        return "profile-root"
    if not re.fullmatch(r"playwright_chromiumdev_profile-[A-Za-z0-9]+", profile.name):
        return "profile-name"
    if read_identity() != ident:
        return "identity-recheck"
    return None


def ui_browser_profile_root_alias(profile, resolved):
    try:
        configured = os.environ.get("TMPDIR")
        if not configured or Path(configured) != profile.parent or not profile.parent.is_absolute():
            return False
        root = Path(configured)
        leaf = profile.lstat()
        return (root == Path(tempfile.gettempdir())
                and resolved.parent == root.resolve(strict=True)
                and resolved.name == profile.name
                and stat.S_ISDIR(leaf.st_mode)
                and os.path.samestat(leaf, resolved.stat()))
    except (OSError, RuntimeError, ValueError):
        return False


def ui_browser_headless_argv_shape(payload):
    # Supplemental labels only for the already refused, exact direct child.
    # A flattened Chrome title cannot authenticate its original argv.
    if len(payload) > 16 * 1024:
        return "; argv=over-limit"
    raw = payload.rstrip(b"\0")
    if not raw:
        return "; argv=empty-argv"
    parts = raw.split(b"\0")
    if not parts[0] or len(parts) > 256 or any(not part for part in parts):
        return "; argv=unverified"
    layout = "nul-vector"
    if len(parts) == 1:
        title = parts[0]
        if (not title.startswith(b"/opt/google/chrome/chrome ")
                or not all(32 <= byte <= 126 for byte in title)):
            return "; argv=unverified"
        parts = title.split()
        if len(parts) > 256:
            return "; argv=unverified"
        layout = "flattened-title"
    flags = parts[1:parts.index(b"--", 1)] if b"--" in parts[1:] else parts[1:]
    modes = [flag for flag in flags if flag in (b"--headless", b"--disable-headless")
             or flag.startswith((b"--headless=", b"--disable-headless="))]
    if len(modes) > 1:
        mode = "ambiguous"
    elif not modes:
        mode = "absent"
    else:
        mode = {
            b"--headless": "literal",
            b"--headless=new": "new-token",
            b"--headless=old": "old-token",
            b"--headless=false": "disable-token",
            b"--headless=0": "disable-token",
            b"--headless=off": "disable-token",
            b"--disable-headless": "disable-token",
        }.get(modes[0], "unrecognized")
    roles = ["version-probe" for flag in flags if flag in (b"--version", b"--product-version")]
    roles += ["typed-child" for flag in flags if flag.startswith(b"--type=")]
    role = roles[0] if len(roles) == 1 else "ambiguous" if roles else "untyped"
    pipes = flags.count(b"--remote-debugging-pipe")
    profiles = sum(flag.startswith(b"--user-data-dir=") for flag in flags)
    shape = ("absent", "one", "multiple")
    return f"; argv={layout}, mode={mode}, role={role}, pipe={shape[min(pipes, 2)]}, profile={shape[min(profiles, 2)]}"


def owned_ui_browser_children(node_pid, previous, *, timeout_sample=False):
    browsers = []
    children = direct_children(node_pid) - previous
    if timeout_sample:
        require(len(children) <= 32, "Too many new children to sample.")
    for key in children:
        proc = Path("/proc") / key
        try:
            if (proc / "exe").resolve(strict=True) != Path("/opt/google/chrome/chrome"):
                continue
            ident = process_identity(int(key))
            if timeout_sample:
                require(ident[0] == node_pid, "The sampled child is no longer owned.")
                with (proc / "cmdline").open("rb") as stream:
                    payload = stream.read(16 * 1024 + 1)
                require(len(payload) <= 16 * 1024, "The sampled child arguments exceeded their bound.")
            else:
                payload = (proc / "cmdline").read_bytes()
            args = payload.rstrip(b"\0").split(b"\0")
            dirs = [Path(os.fsdecode(item[16:])) for item in args if item.startswith(b"--user-data-dir=")]
            refusal = ui_browser_profile_refusal(
                node_pid, ident, args, dirs, lambda: process_identity(int(key)), timeout_sample=timeout_sample)
            shape = ui_browser_headless_argv_shape(payload) if refusal == "headless" and not timeout_sample else ""
            require(refusal is None,
                    f"UI Start did not create an owned temporary headless browser (check={refusal}{shape}).")
            if timeout_sample:
                require((proc / "exe").resolve(strict=True) == Path("/opt/google/chrome/chrome")
                        and os.path.samestat((proc / "exe").stat(), Path("/opt/google/chrome/chrome").stat())
                        and process_identity(int(key)) == ident,
                        "The sampled browser identity changed.")
            browsers.append((int(key), ident, dirs[0]))
        except (FileNotFoundError, ProcessLookupError):
            if timeout_sample:
                raise
            continue
    return browsers


def ui_start_timeout_chrome_status(node_pid, parent_identity, previous):
    try:
        if process_identity(node_pid) == parent_identity:
            browsers = owned_ui_browser_children(node_pid, previous, timeout_sample=True)
            if process_identity(node_pid) == parent_identity and len(browsers) <= 1:
                return "yes" if browsers else "no"
    except (OSError, RuntimeError, ValueError):
        pass
    return "unverified"


UI_START_LAUNCH_NONCE = "X-Relai-Acceptance-Ui-Nonce"
UI_START_LAUNCH_HEADER = "X-Relai-Acceptance-Ui-Launch"
BROWSER_START_LAUNCH_NONCE = "X-Relai-Acceptance-Browser-Nonce"
BROWSER_START_LAUNCH_HEADER = "X-Relai-Acceptance-Browser-Launch"


@contextmanager
def ui_launch_observation():
    try:
        yield
    except (OSError, ValueError):
        raise RuntimeError("Installed UI launch custody observation was interrupted.") from None


def resolve_ui_launch_path(path):
    try:
        return path.resolve(strict=True)
    except RuntimeError:
        # Some Python versions expose raw paths for symlink loops.
        raise OSError("Invalid UI custody path.") from None


def ui_launch_profiles(root):
    names = set()
    with os.scandir(root) as entries:
        for count, entry in enumerate(entries):
            require(count < 4096, "UI fixture temporary directory inventory exceeded its bound.")
            if re.fullmatch(r"playwright_chromiumdev_profile-[A-Za-z0-9]+", entry.name):
                names.add(entry.name)
    return names


def ui_launch_digest(nonce, sid, node_pid, pid, stamp, chrome, root, name, profile, *, browser=False):
    domain = "relai-deb-browser-launch-v1" if browser else "relai-deb-ui-launch-v1"
    fields = (domain, nonce, sid, node_pid, pid, stamp, chrome.st_dev, chrome.st_ino,
              root.st_dev, root.st_ino, name, profile.st_dev, profile.st_ino)
    return hashlib.sha256("\0".join(map(str, fields)).encode("ascii")).hexdigest()


def verify_ui_launch_custody(node_pid, service_identity, previous, root, root_pin, profiles, chrome_pin, sid, launch,
                             *, browser=False):
    with ui_launch_observation():
        session_pattern = r"browser_[A-Za-z0-9_-]{32}" if browser else r"ui_[A-Za-z0-9_-]{32}"
        require(re.fullmatch(session_pattern, sid) and re.fullmatch(r"[a-f0-9]{32}", launch.get("nonce") or "")
                and re.fullmatch(r"[a-f0-9]{64}", launch.get("digest") or "") is not None
                and process_identity(node_pid) == service_identity,
                "Missing request-bound UI launch witness or changed installed service.")
        chrome = Path("/opt/google/chrome/chrome")
        children = []
        for key in direct_children(node_pid) - previous:
            proc = Path("/proc") / key
            try:
                if resolve_ui_launch_path(proc / "exe") == chrome:
                    children.append((int(key), proc))
            except (FileNotFoundError, ProcessLookupError):
                continue
        require(children, "Missing exact UI browser process (check=no-verified-child).")
        require(len(children) == 1, "Ambiguous exact UI browser processes (check=multiple-verified-children).")
        pid, proc = children[0]
        ident = process_identity(pid)
        exe = (proc / "exe").stat()
        require(ident[0] == node_pid and os.path.samestat(exe, chrome_pin),
                "UI launch witness did not name the owned installed Chrome.")
        remaining = ui_launch_profiles(root) - profiles
        require(len(remaining) == 1 and resolve_ui_launch_path(root) == root
                and os.path.samestat(root.stat(), root_pin), "Expected one new profile under the pinned UI temporary root.")
        temporary = root / next(iter(remaining))
        leaf = temporary.lstat()
        require(stat.S_ISDIR(leaf.st_mode) and not leaf.st_mode & 0o077 and leaf.st_uid == os.getuid()
                and resolve_ui_launch_path(temporary) == temporary, "UI launch profile is not owner-private and canonical.")
        expected = ui_launch_digest(launch["nonce"], sid, node_pid, pid, ident[1], exe, root_pin, temporary.name, leaf,
                                    browser=browser)
        require(secrets.compare_digest(launch["digest"], expected), "UI launch witness did not match the live child and profile.")

        with (proc / "cmdline").open("rb") as stream:
            payload = stream.read(16 * 1024 + 1)
        require(len(payload) <= 16 * 1024, "Live UI Chrome arguments exceeded their observation bound.")
        args = payload.rstrip(b"\0").split(b"\0")
        if len(args) == 1:
            # Linux may display one flattened process title. This branch never
            # reads switches from it; the matched pre-exec witness owns argv.
            require(args[0].startswith(os.fsencode(chrome) + b" "), "Unexpected live UI Chrome process title.")
        elif browser:
            require(browser_stop_process_profile(node_pid, ident, payload, proc / "exe", chrome_pin) == temporary,
                    "Live Browser profile disagreed with the launch witness.")
        else:
            dirs = [Path(os.fsdecode(item[16:])) for item in args if item.startswith(b"--user-data-dir=")]
            require(dirs == [temporary] and ui_browser_profile_refusal(
                node_pid, ident, args, dirs, lambda: process_identity(pid), timeout_sample=False) is None,
                "Live UI Chrome argv disagreed with the launch witness.")
        require(resolve_ui_launch_path(proc / "exe") == chrome and os.path.samestat((proc / "exe").stat(), exe)
                and process_identity(pid) == ident and process_identity(node_pid) == service_identity
                and os.path.samestat(root.stat(), root_pin) and os.path.samestat(temporary.lstat(), leaf),
                "UI Chrome, profile or parent changed during custody observation.")
        return pid, ident, temporary, leaf


def require_browser_close_tab_denial(reply, probe):
    expected = {669: "BROWSER_SESSION_TASK_MISMATCH", 670: "NATIVE_ACTION_UNAVAILABLE"}.get(probe)
    result = reply.get("result")
    body = result.get("structuredContent") if isinstance(result, dict) else None
    require(expected is not None and "error" not in reply and isinstance(body, dict)
            and result.get("isError") is True and body.get("ok") is False and body.get("errorCode") == expected
            and all(isinstance(part, dict) and part.get("type") == "text" for part in result.get("content", []))
            and not any(key in body for key in ("sessionId", "tabId", "activeTabId", "tabs", "status", "url",
                                                "title", "profile", "handoff", "count", "closeFailed", "ordinal")),
            "The scoped installed Browser Close Tab refusal was not exact.")


def prove_selected_deb_browser_close_tab(call, request, node_pid, owner, other, session, active, survivor):
    # Run inside the existing headed fixture on two live ephemera. The exact
    # same active tab must survive both denials to reach the positive close.
    close = {"sessionId": session, "tabId": active}
    wrong = call(669, "tools/call", request("close_tab", **close, work_id=other), refusal="browser-close-tab")
    failures = [wrong]
    if WITHHELD_OBSERVER_ORIGIN is not None:
        with withheld_deb_owner(node_pid, owner):
            failures.append(call(670, "tools/call", request("close_tab", **close), refusal="browser-close-tab"))
    for failure in failures:
        wire = json.dumps(failure)
        require(not any(secret in wire for secret in (session, active, survivor)),
                "Refused Browser Close Tab leaked private browser identity.")
    positive = call(668, "tools/call", request("close_tab", **close), canonical=True)["structuredContent"]
    require(positive.get("ok") is True and positive.get("workspace") == PROJECT_ALIAS
            and positive.get("action") == "close_tab" and positive.get("status") == "closed"
            and positive.get("sessionId") == session and positive.get("tabId") == active
            and positive.get("activeTabId") == survivor and positive.get("profile") == "ephemeral"
            and "handoff" not in positive and active != survivor
            and not any(key in positive for key in ("closeFailed", "ordinal", "browserCloseTab", "browserCloseTabRequest")),
            "The installed Browser Close Tab removed the wrong page or lost the surviving active slot.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_BROWSER_CLOSE_TAB_OWNER_LOSS=same-app authenticated denied active-tab-and-survivor", flush=True)


def browser_stop_process_profile(node_pid, ident, payload, executable, chrome_pin):
    require(len(payload) <= 16 * 1024, "Browser Stop process arguments exceeded their bound.")
    argv = payload.rstrip(b"\0").split(b"\0")
    profiles = [Path(os.fsdecode(arg[16:])) for arg in argv if arg.startswith(b"--user-data-dir=")]
    if ident[0] != node_pid:
        check = "parent"
    elif b"--remote-debugging-pipe" not in argv:
        check = "debug-pipe"
    elif any(re.fullmatch(rb"--headless(?:=.*)?", arg) for arg in argv):
        check = "headless"
    elif len(profiles) != 1:
        check = "profile-arity"
    elif not os.path.samestat(executable.stat(), chrome_pin):
        check = "executable-inode"
    else:
        return profiles[0]
    # Only describe the argv shape after refusal. A flattened title cannot authorize any switch.
    shape = ui_browser_headless_argv_shape(payload)
    raise RuntimeError(f"Browser Stop did not observe the owned headed process (check={check}{shape}).")


def prove_selected_deb_browser_start(call, node_pid, owner, work, other):
    """Independent headed persistent Start/reuse on the authenticated service."""
    titles = {"/first": "Installed tab one", "/start-denied": "Prospective denied Browser"}
    cookie = "relai_disposable_start=bound-fixture"

    class InertPage(BaseHTTPRequestHandler):
        def do_GET(self):
            if (self.path not in titles or self.client_address[0] != "127.0.0.1"
                    or self.headers.get("Host") != f"127.0.0.1:{self.server.server_port}"):
                self.send_error(404)
                return
            self.server.visits.append(self.path)
            self.send_response(200)
            if self.path == "/first":
                self.server.cookie_seen.append(self.headers.get("Cookie", "") == cookie)
                self.send_header("Set-Cookie", cookie + "; Path=/; HttpOnly; SameSite=Strict")
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Security-Policy", "default-src 'none'; base-uri 'none'")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(f"<!doctype html><title>{titles[self.path]}</title><main>Private fixture</main>".encode())

        def log_message(self, *_):
            pass

    require(work and other and work != other, "Browser Start requires separately attributed fixture Works.")
    session = None

    def request(action, **options):
        return {"name": "relai_browser", "arguments": {
            "workspace": PROJECT_ALIAS, "work_id": work, "action": action, **options}}

    with ThreadingHTTPServer(("127.0.0.1", 0), InertPage) as page:
        page.visits = []
        page.cookie_seen = []
        server = Thread(target=page.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        server.start()
        base = f"http://127.0.0.1:{page.server_port}"
        try:
            left = call(700, "tools/call", request("start", profile="persistent", url=base + "/first",
                        width=801.75, height=602.5, timeoutMs=2500), canonical=True)["structuredContent"]
            session = left.get("sessionId")
            require(left.get("ok") is True and left.get("workspace") == PROJECT_ALIAS
                    and left.get("action") == "start" and "profile" not in left and isinstance(session, str)
                    and re.fullmatch(r"browser_[A-Za-z0-9_-]{32}", session)
                    and left.get("browserEngine") == "chromium" and left.get("browserProduct") == "Google Chrome"
                    and "url" not in left and left.get("title") == titles["/first"]
                    and left.get("statusCode") == 200 and left.get("activeTabId") == left.get("tabId")
                    and left.get("viewport") == {"width": 801, "height": 602} and "reused" not in left,
                    "The installed Browser Start did not return the compact attributed session.")
            reused = call(701, "tools/call", request("start", url=base + "/first", timeoutMs=2500),
                          canonical=True)["structuredContent"]
            require(reused.get("ok") is True and reused.get("action") == "start"
                    and reused.get("reused") is True and reused.get("profile") == "persistent"
                    and reused.get("sessionId") == session and reused.get("activeTabId") == left.get("tabId")
                    and "viewport" not in reused and "url" not in reused and reused.get("title") == titles["/first"]
                    and reused.get("statusCode") == 200 and page.cookie_seen == [False, True],
                    "Installed Browser Start did not reuse its attributed disposable profile and synthetic cookie.")
            if WITHHELD_OBSERVER_ORIGIN is not None:
                with withheld_deb_owner(node_pid, owner):
                    denied_start = call(709, "tools/call", request("start", work_id=other, profile="ephemeral",
                                       url=base + "/start-denied"), refusal="browser-start")
                serial = json.dumps(denied_start)
                require(not any(secret in serial for secret in (session, base, cookie, *titles.values())),
                        "Refused Browser Start disclosed fixture browser data.")
            require(page.visits == ["/first", "/first"],
                    "Browser Start reuse reached a withheld or unexpected page.")
        finally:
            try:
                if session:
                    stopped = call(703, "tools/call", request("stop", sessionId=session), canonical=True)["structuredContent"]
                    require(stopped.get("ok") is True and stopped.get("status") == "stopped"
                            and stopped.get("sessionId") == session, "The installed Browser Stop did not drain.")
            finally:
                page.shutdown()
                server.join()
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_BROWSER_START_OWNER_LOSS=same-app authenticated denied restored closed", flush=True)


def require_browser_fixture_png(encoded, image, *, full_page, expected):
    try:
        png = base64.b64decode(encoded, validate=True)
    except (TypeError, ValueError):
        png = b""
    width, height = (int.from_bytes(png[16:20], "big"), int.from_bytes(png[20:24], "big")) if len(png) >= 24 else (0, 0)
    checks = {
        "bytes": len(png) >= 24 and len(png) == image.get("bytes"),
        "base64": base64.b64encode(png).decode("ascii") == encoded,
        "header": png[:16] == b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR",
        "metadata": (width, height) == (image.get("width"), image.get("height")),
        "geometry": (width, height) == expected,
    }
    outcome = ", ".join(f"{key}={str(passed).lower()}" for key, passed in checks.items())
    stage = "full-page" if full_page else "viewport"
    require(all(checks.values()), f"Browser Screenshot PNG proof failed (stage={stage}, {outcome}, "
            f"actual={width}x{height}, expected={expected[0]}x{expected[1]}).")


def browser_tabs_witness_state(observed):
    # The public tool envelope adds a fresh per-invocation timeline. Compare
    # every other field, including the entire ordered tab rows, across the mask.
    return {key: value for key, value in observed.items() if key != "timeline"}


def prove_selected_deb_browser_tabs(call, node_pid, owner, work, other, project, profile_state):
    """Bounded installed browser proofs including the Resume, Download, Upload, and Stop sequence."""
    navigate_from, navigate_to = "/navigate-redirect?private=fixture", "/navigate-target?private=fixture"
    titles = {"/first": "Installed tab one", "/second": "Installed tab two", "/denied": "Browser denied-route canary",
              navigate_to: "Installed Navigate destination"}
    # Full-page pixels cover this exact document, not the headed viewport.
    # Only /first can load the fixture's exact stylesheet.
    capture_viewport, capture_document = (1440, 900), (1536, 1536)
    capture_style = ("html,body,h1{margin:0;padding:0}main{"
                     f"width:{capture_document[0]}px;height:{capture_document[1]}px;overflow:hidden"
                     "}")
    capture_hash = base64.b64encode(hashlib.sha256(capture_style.encode()).digest()).decode("ascii")
    upload_name, upload_bytes = "upload-note.txt", b"inert staged upload\n"
    upload_path = project / upload_name
    clicked_title = titles[navigate_to] + " | Fixture clicks 1"
    # This same still-visible button remains effect-capable under the mask:
    # every click changes the title even if the late retained read fails.
    script = ("const f=document.querySelector('#fixture-upload'),b=document.querySelector('#fixture-late');"
              "let held,assignments=0,clicks=0;f.addEventListener('change',()=>{held=f.files[0];"
              "document.title=++assignments===1&&held?.name==='upload-note.txt'&&held.size===20"
              "?'Assigned inert file':'Unexpected upload assignment';});b.addEventListener('click',async()=>"
              "{document.title='Installed Navigate destination | Fixture clicks '+(++clicks);"
              "if(assignments===1&&await held?.text()===\"inert staged upload\\n\"){b.dataset.confirmed='yes';}});")
    csp_hash = base64.b64encode(hashlib.sha256(script.encode()).digest()).decode("ascii")
    def retained_uploads():
        return list(profile_state.glob("browser-upload-*"))
    require(not retained_uploads(), "The disposable profile contains a prior staged Browser Upload.")

    generated = b"Inert local browser download.\n"
    report = "browser-report/browser-download.txt"
    target = project / report
    require(not os.path.lexists(target.parent), "A fresh Browser Download directory is required.")

    class InertPage(BaseHTTPRequestHandler):
        def do_GET(self):
            if ((self.path not in titles and self.path not in (navigate_from, "/go-second", "/fixture.txt")) or self.client_address[0] != "127.0.0.1"
                    or self.headers.get("Host") != f"127.0.0.1:{self.server.server_port}"):
                self.send_error(404)
                return
            self.server.visits.append(self.path)
            if self.path in (navigate_from, "/go-second"):
                self.send_response(302)
                self.send_header("Location", navigate_to if self.path == navigate_from else "/second")
                self.send_header("Cache-Control", "no-store")
                self.send_header("Connection", "close")
                self.end_headers()
                return
            self.send_response(200)
            if self.path == "/fixture.txt":
                self.send_header("Content-Type", "text/plain")
                self.send_header("Content-Disposition", 'attachment; filename="fixture.txt"')
                self.send_header("Content-Length", str(len(generated)))
                self.send_header("Cache-Control", "no-store")
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(generated)
                return
            self.send_header("Content-Type", "text/html; charset=utf-8")
            capture_page, upload_page = self.path == "/first", self.path == navigate_to
            capture_markup = f"<style>{capture_style}</style>" if capture_page else ""
            controls = ('<input type="file" id="fixture-upload"><button id="fixture-late">Read inert file</button>'
                        + '<script>' + script + '</script>') if upload_page else ''
            self.send_header("Content-Security-Policy", "default-src 'none'; base-uri 'none'; form-action 'none'"
                             + (f"; style-src 'sha256-{capture_hash}'" if capture_page else "")
                             + (f"; script-src 'sha256-{csp_hash}'" if upload_page else ""))
            self.send_header("Cache-Control", "no-store")
            self.send_header("Connection", "close")
            self.end_headers()
            anchor = ('<a id="fixture-download" href="/fixture.txt" download="fixture.txt">Download</a>'
                      if self.path == navigate_to else "")
            heading = ("Browser semantic fixture Ω 🚀" if self.path == "/first" else
                       "Inert redirected fixture" if self.path == navigate_to else "Browser layout fixture")
            rows = ("".join(f'<button id="layout-row-{i}-{"x" * 180}" aria-label="Layout marker 🚀">Inert</button>'
                            for i in range(390)) if self.path == "/second" else "")
            self.wfile.write((f"<!doctype html><title>{titles[self.path]}</title>{capture_markup}<main><h1>{heading}</h1>"
                              f"{rows}{anchor}{controls}</main>").encode())

        def log_message(self, *_):
            pass

    require(work and other and work != other, "Browser Tabs requires separately attributed fixture Works.")
    session = None

    def request(action, **options):
        return {"name": "relai_browser", "arguments": {
            "workspace": PROJECT_ALIAS, "work_id": work, "action": action, **options}}

    with ThreadingHTTPServer(("127.0.0.1", 0), InertPage) as page:
        page.visits = []
        server = Thread(target=page.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        server.start()
        base = f"http://127.0.0.1:{page.server_port}"
        try:
            parent_identity = process_identity(node_pid)
            previous = direct_children(node_pid)
            with ui_launch_observation():
                root = resolve_ui_launch_path(Path(tempfile.gettempdir()))
                root_pin = root.stat()
                profiles = ui_launch_profiles(root)
                chrome_pin = Path("/opt/google/chrome/chrome").stat()
            launch = {"nonce": secrets.token_hex(16)}
            left = call(644, "tools/call", request("start", profile="ephemeral", url=base + "/first"),
                        canonical=True, browser_start_launch=launch)["structuredContent"]
            session = left.get("sessionId")
            require(left.get("ok") is True and left.get("workspace") == PROJECT_ALIAS
                    and left.get("action") == "start" and "profile" not in left and isinstance(session, str)
                    and re.fullmatch(r"browser_[A-Za-z0-9_-]{32}", session),
                    "The installed Browser Start did not return the compact attributed session.")
            # The authenticated pre-exec witness, not a flattened process
            # title, identifies the headed flags and the one disposable profile.
            browser_pid, browser_ident, tmp_profile, profile_pin = verify_ui_launch_custody(
                node_pid, parent_identity, previous, root, root_pin, profiles, chrome_pin, session, launch, browser=True)

            def require_browser_alive():
                require(process_identity(node_pid) == parent_identity and os.path.samestat(root.stat(), root_pin)
                        and process_identity(browser_pid) == browser_ident
                        and resolve_ui_launch_path(tmp_profile) == tmp_profile
                        and os.path.samestat(tmp_profile.lstat(), profile_pin)
                        and os.path.samestat((Path("/proc") / str(browser_pid) / "exe").stat(), chrome_pin),
                        "A refused Browser Stop changed the owned process.")

            def open_page(number, route, title_path, *, distinct_from):
                require(ADDITIONAL_ACTION_PROBES.get(number) == "relai_browser:open_tab",
                        "Missing installed Browser Open Tab proof slot.")
                visit_start = len(page.visits)
                opened = call(number, "tools/call", request("open_tab", sessionId=session, url=base + route),
                              canonical=True)["structuredContent"]
                tab_id = opened.get("tabId")
                # Compact HTTP omits an unchanged URL, but not an actual redirect.
                if route == title_path:
                    url_matches = "url" not in opened
                    expected_visits = [route]
                else:
                    url_matches = opened.get("url") == base + title_path
                    expected_visits = [route, title_path]
                require(opened.get("ok") is True and opened.get("workspace") == PROJECT_ALIAS
                        and opened.get("action") == "open_tab" and opened.get("sessionId") == session
                        and opened.get("profile") == "ephemeral" and tab_id not in distinct_from
                        and isinstance(tab_id, str) and re.fullmatch(r"tab_[A-Za-z0-9_-]{20,160}", tab_id)
                        and opened.get("activeTabId") == tab_id
                        and url_matches and opened.get("title") == titles[title_path]
                        and opened.get("statusCode") == 200 and "handoff" not in opened
                        and not any(key in opened for key in ("destination", "ordinal", "browserOpenTabRequest"))
                        and page.visits[visit_start:] == expected_visits,
                        f"Browser Open Tab probe {number} did not preserve the exact newly active tab and its response.")
                return opened

            right = open_page(645, "/go-second", "/second", distinct_from=(left.get("tabId"),))
            wrong_open = call(666, "tools/call",
                              request("open_tab", sessionId=session, work_id=other, url=base + "/denied"),
                              refusal="browser-open-tab-task")
            for probe, full_page, live, path in ((690, False, right, "/second"), (691, True, left, "/first")):
                capture = request("screenshot", sessionId=session,
                                  **({"tabId": live["tabId"], "fullPage": True} if full_page else {}))
                reply = call(probe, "tools/call", capture, canonical=True)
                shot = reply["structuredContent"]
                image, viewport = shot.get("image"), shot.get("viewport")
                parts = [item for item in reply.get("content", []) if item.get("type") == "image"]
                require(shot.get("ok") is True and shot.get("workspace") == PROJECT_ALIAS
                        and shot.get("action") == "screenshot" and shot.get("sessionId") == session
                        and shot.get("tabId") == shot.get("activeTabId") == live.get("tabId")
                        and shot.get("url") == base + path and shot.get("title") == titles[path]
                        and viewport == {"width": capture_viewport[0], "height": capture_viewport[1]}
                        and isinstance(image, dict)
                        and image.get("mimeType") == "image/png" and image.get("fullPage") is full_page
                        and "data" not in image and len(parts) == 1 and parts[0].get("mimeType") == "image/png"
                        and isinstance(parts[0].get("data"), str) and len(parts[0]["data"]) < 128 * 1024,
                        "Installed Browser Screenshot did not return one attributed PNG.")
                require_browser_fixture_png(parts[0]["data"], image, full_page=full_page,
                                            expected=capture_document if full_page else capture_viewport)
            foreign_shot = call(698, "tools/call", request("screenshot", sessionId=session, work_id=other),
                                refusal="browser-screenshot-task")

            def snapshot(probe, tab, path, **options):
                observed = call(probe, "tools/call", request("snapshot", sessionId=session, tabId=tab, **options),
                                canonical=True)["structuredContent"]
                require(observed.get("ok") is True and observed.get("action") == "snapshot"
                        and observed.get("workspace") == PROJECT_ALIAS and observed.get("sessionId") == session
                        and observed.get("tabId") == observed.get("activeTabId") == tab
                        and observed.get("url") == base + path and observed.get("title") == titles[path]
                        and isinstance(observed.get("snapshot"), str)
                        and not any(key in observed for key in ("snapshotPrefix", "units", "suffix", "ordinal", "maxUnits")),
                        "Browser Snapshot did not observe exactly the attributed local tab.")
                return observed

            semantic = snapshot(710, left["tabId"], "/first")
            require(semantic.get("detail") == "semantic" and semantic.get("truncated") is False
                    and "Browser semantic fixture Ω 🚀" in semantic["snapshot"]
                    and "layout-row-" not in semantic["snapshot"],
                    "Browser Snapshot did not preserve the stock semantic projection.")
            layout = snapshot(711, right["tabId"], "/second", detail="layout", timeoutMs=2500)
            text = layout["snapshot"]
            suffix = "\n[truncated]"
            require("detail" not in layout and layout.get("truncated") is True
                    and text.startswith("viewport ") and "button#layout-row-0-" in text
                    and "Layout marker 🚀" in text and text.endswith(suffix)
                    and len(text.encode("utf-16-le", errors="surrogatepass")) // 2 == 65536 + len(suffix)
                    and len(text) < 65536 + len(suffix),
                    "Browser Snapshot did not apply the stock UTF-16 cap with its exact suffix.")
            wrong_snapshot = call(718, "tools/call", request("snapshot", sessionId=session,
                                  tabId=right["tabId"], work_id=other), refusal="browser-snapshot-task")
            require(ADDITIONAL_ACTION_PROBES.get(668) == "relai_browser:close_tab",
                    "Missing installed Browser Close Tab proof slot.")
            prove_selected_deb_browser_close_tab(call, request, node_pid, owner, other, session,
                                                 right["tabId"], left["tabId"])
            # Allocate the actual later Navigate/Handoff target through a
            # second pinned Open Tab, not with an unobserved setup action.
            protected = open_page(654, "/first", "/first", distinct_from=(left["tabId"], right["tabId"]))
            nav_target = {"sessionId": session, "tabId": protected["tabId"]}
            wrong_navigate = call(688, "tools/call",
                                  request("navigate", **nav_target, work_id=other, url=base + "/denied"),
                                  refusal="browser-navigate")
            moved = call(680, "tools/call", request("navigate", **nav_target, url=base + navigate_from),
                         canonical=True)["structuredContent"]
            require(moved.get("ok") is True and moved.get("workspace") == PROJECT_ALIAS
                    and moved.get("action") == "navigate" and moved.get("sessionId") == session
                    and moved.get("tabId") == moved.get("activeTabId") == protected["tabId"]
                    and moved.get("profile") == "ephemeral" and "handoff" not in moved
                    and moved.get("url") == base + "/navigate-target?[redacted]"
                    and moved.get("title") == titles[navigate_to] and moved.get("statusCode") == 200
                    and "private=fixture" not in json.dumps(moved),
                    "The installed Browser Navigate did not preserve the held tab and redacted redirect.")
            # Handoff transfers that same live and now redirected page.
            tab = nav_target
            handoff = {**tab, "reason": "user_input"}

            action = {**tab, "interaction": "click", "target": {"by": "css", "value": "#fixture-late"},
                      "timeoutMs": 5000}
            visible = request("interact", sessionId=session, interaction="wait", state="visible", timeoutMs=2500,
                              target={"by": "role", "value": "heading", "name": "Inert redirected fixture", "exact": True})
            held = call(720, "tools/call", request("handoff", **handoff), canonical=True)["structuredContent"]
            state = held.get("handoff") or {}
            require(held.get("ok") is True and held.get("action") == "handoff" and held.get("sessionId") == session
                    and held.get("tabId") == tab["tabId"] and held.get("activeTabId") == tab["tabId"]
                    and held.get("status") == "user_input_required" and state.get("active") is True
                    and held.get("userInputRequired") is True and 'action "resume"' in held.get("nextAction", "")
                    and state.get("reason") == "user_input" and held.get("url") == base + "/navigate-target?[redacted]"
                    and held.get("title") == titles[navigate_to],
                    "Browser Handoff did not yield the exact already-owned inert tab.")
            call(724, "tools/call", request("snapshot", **tab), refusal="browser-handoff-user")
            denied_wait = call(696, "tools/call", visible, refusal="browser-wait-user")
            denied_user = call(674, "tools/call", request("interact", **action), refusal="browser-interact-user")
            denied_shot = call(697, "tools/call", request("screenshot", **tab), refusal="browser-screenshot-user")
            # The fixture owner issues the real explicit release. There is
            # no login page, credential, consent imitation or page input.
            resume = request("resume", sessionId=session)
            wrong_resume = call(678, "tools/call", request("resume", sessionId=session, work_id=other),
                                refusal="browser-resume-task")
            still_held = call(681, "tools/call", request("snapshot", **tab), refusal="browser-resume-handoff")
            withheld_resume = retained = {}
            if WITHHELD_OBSERVER_ORIGIN is not None:
                # The existing bind-mount mask restores the same sealed
                # executable. Only the positive, explicit Resume may release
                # this exact live browser's already-held user gate.
                with withheld_deb_owner(node_pid, owner):
                    withheld_resume = call(679, "tools/call", resume, refusal="browser-resume")
                    retained = call(683, "tools/call", request("snapshot", **tab), refusal="browser-resume-handoff")
            for failure in (wrong_resume, still_held, withheld_resume, retained):
                require(not any(secret in json.dumps(failure) for secret in (session, tab["tabId"], base, *titles.values())),
                        "Refused Browser Resume disclosed fixture browser control data.")
            resumed = call(677, "tools/call", resume, canonical=True)["structuredContent"]
            require(resumed.get("ok") is True and resumed.get("workspace") == PROJECT_ALIAS
                    and resumed.get("action") == "resume" and resumed.get("sessionId") == session
                    and resumed.get("status") == "ready" and resumed.get("activeTabId") == tab["tabId"]
                    and resumed.get("profile") == "ephemeral"
                    and not any(key in resumed for key in ("handoff", "control", "ordinal", "turn", "snapshot")),
                    "Explicit Browser Resume did not release the same inert tab.")
            wrong_handoff = call(721, "tools/call", request("handoff", **handoff, work_id=other),
                                 refusal="browser-handoff-task")
            wrong = call(641, "tools/call", request("tabs", sessionId=session, work_id=other),
                         canonical=True, refusal="browser-tabs-task")
            def download(path, task=work):
                return request("download", sessionId=session, tabId=protected["tabId"], work_id=task,
                               path=path, interaction="click", target={"by": "css", "value": "#fixture-download"})

            saved = call(770, "tools/call", download(report), canonical=True)["structuredContent"]
            require(saved.get("ok") is True and saved.get("action") == "download"
                    and saved.get("workspace") == PROJECT_ALIAS and saved.get("sessionId") == session
                    and saved.get("tabId") == saved.get("activeTabId") == protected["tabId"]
                    and saved.get("bytes") == len(generated)
                    and saved.get("sha256") == hashlib.sha256(generated).hexdigest()
                    and saved.get("suggestedFilename") == "fixture.txt" and saved.get("changed") is True
                    and not any(key in saved for key in ("path", "filenameSha256", "rootDev", "rootIno")),
                    "Installed Browser Download did not preserve the compact generated-file receipt.")
            foreign = call(778, "tools/call", download("browser-report/foreign.txt", other),
                           refusal="browser-download-task")
            with upload_path.open("xb") as stream:
                stream.write(upload_bytes)
            assignment = {"sessionId": session, "tabId": protected["tabId"], "path": upload_name,
                          "target": {"by": "css", "value": "#fixture-upload"}, "timeoutMs": 5000}
            assigned = call(760, "tools/call", request("upload", **assignment), canonical=True)["structuredContent"]
            require(assigned.get("ok") is True and assigned.get("action") == "upload"
                    and assigned.get("interaction") == "upload" and assigned.get("workspace") == PROJECT_ALIAS
                    and assigned.get("sessionId") == session and assigned.get("tabId") == protected["tabId"]
                    and assigned.get("activeTabId") == protected["tabId"]
                    and assigned.get("title") == "Assigned inert file" and assigned.get("bytes") == len(upload_bytes)
                    and not any(key in assigned for key in ("path", "ino", "dev")),
                    "Installed Browser Upload did not assign the exact file in the owned tab.")
            retained = retained_uploads()
            require(len(retained) == 1, "Upload did not retain exactly one private snapshot.")
            stage_info = retained[0].lstat()
            staged_file = retained[0] / upload_name
            staged_info, source_info = staged_file.lstat(), upload_path.lstat()
            require(stat.S_ISDIR(stage_info.st_mode) and stat.S_IMODE(stage_info.st_mode) == 0o700
                    and stat.S_ISREG(staged_info.st_mode) and stat.S_IMODE(staged_info.st_mode) == 0o400
                    and staged_info.st_nlink == 1 and staged_info.st_uid == stage_info.st_uid == source_info.st_uid
                    and not os.path.samestat(staged_info, source_info),
                    "Upload snapshot was not a separate owner-private regular file.")
            require(staged_file.read_bytes() == upload_bytes and upload_path.read_bytes() == upload_bytes,
                    "Upload did not retain a private unchanged snapshot.")
            foreign_upload = call(768, "tools/call", request("upload", work_id=other, **assignment),
                                  refusal="browser-upload-task")
            require(retained_uploads() == retained, "A refused foreign Work created or removed Upload staging.")
            replacement = project / "replacement-upload-note.txt"
            with replacement.open("xb") as stream:
                stream.write(b"replaced workspace source")
            replacement.replace(upload_path)
            require(not os.path.samestat(upload_path.lstat(), source_info),
                    "The late-read test did not replace the original Workspace file.")
            foreign_interact = call(672, "tools/call", request("interact", work_id=other, **action),
                                    refusal="browser-interact-task")
            for number, interaction, selector in ((766, "click", "#fixture-late"),
                                                  (767, "wait", "#fixture-late[data-confirmed=yes]")):
                result = call(number, "tools/call", request("interact", sessionId=session, tabId=protected["tabId"],
                    interaction=interaction, target={"by":"css","value":selector}, timeoutMs=5000),
                    canonical=True)["structuredContent"]
                require(result.get("ok") is True and result.get("action") == "interact"
                        and result.get("workspace") == PROJECT_ALIAS and result.get("work_id", work) == work
                        and result.get("sessionId") == session and result.get("tabId") == protected["tabId"]
                        and result.get("activeTabId") == protected["tabId"] and result.get("title") == clicked_title
                        and result.get("url") == base + "/navigate-target?[redacted]"
                        and not any(key in result for key in ("target", "interaction", "ordinal", "input", "state")),
                        "Owned Interact must confirm one click and Chromium's late read of the original staged bytes.")
            require(retained_uploads() == retained, "The Browser Upload was released before context closure.")

            def tabs_witness(number):
                observed = call(number, "tools/call", request("tabs", sessionId=session),
                                canonical=True)["structuredContent"]
                expected = [(left["tabId"], False, base + "/first", titles["/first"]),
                            (protected["tabId"], True, base + "/navigate-target?[redacted]", clicked_title)]
                rows = observed.get("tabs")
                require(observed.get("ok") is True and observed.get("workspace") == PROJECT_ALIAS
                        and observed.get("work_id", work) == work and observed.get("action") == "tabs"
                        and observed.get("sessionId") == session and observed.get("activeTabId") == protected["tabId"]
                        and observed.get("profile") == "ephemeral" and "handoff" not in observed
                        and observed.get("count") == 2 and isinstance(rows, list) and len(rows) == 2
                        and expected[0][0] != expected[1][0]
                        and all(isinstance(row, dict) and re.fullmatch(r"tab_[A-Za-z0-9_-]{20,160}", row.get("tabId") or "")
                                for row in rows)
                        and [tuple(row.get(key) for key in ("tabId", "active", "url", "title")) for row in rows] == expected
                        and "private=fixture" not in json.dumps(observed),
                        "The installed read-only Tabs route lost same-Work ownership, active tab, or exact ordered tab metadata.")
                require_browser_alive()
                return browser_tabs_witness_state(observed)

            before_mask = tabs_witness(640)
            stop = request("stop", sessionId=session)
            foreign_stop = call(647, "tools/call", request("stop", sessionId=session, work_id=other),
                                refusal="browser-stop-task")
            require_browser_alive()
            if WITHHELD_OBSERVER_ORIGIN is not None:
                relatives = ("relai-service-runtime.json", "src/browser/interactOwner.js",
                             "src/browser/browserRuntime.ts", "src/browser/playwrightBrowserDriver.ts",
                             "src/browser/playwrightPrimitives.ts", "src/mcp/installedBrowserInteract.js",
                             "node_modules/playwright-core/package.json")
                deps = [SERVICE_ROOT / name for name in relatives]

                def dependencies():
                    pins = []
                    for file in deps:
                        info = file.lstat()
                        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1
                                and file.resolve(strict=True) == file and os.access(file, os.R_OK),
                                "Browser Interact cannot test an owner mask that conceals its ordinary dependencies.")
                        pins.append((info.st_dev, info.st_ino, info.st_mode, info.st_nlink, info.st_size,
                                     info.st_mtime_ns, info.st_ctime_ns))
                    return pins

                before_dependencies = dependencies()
                require(deps[1].read_bytes() == b"export { browserInteract } from '../mcp/installedBrowserInteract.js';\n",
                        "The exact installed Debian Browser Interact registration was not replaced.")
                with withheld_deb_owner(node_pid, owner):
                    require(dependencies() == before_dependencies,
                            "Withholding the canonical executable altered Browser Interact dependencies.")
                    withheld = call(642, "tools/call", request("tabs", sessionId=session), refusal="browser-tabs")
                    withheld_stop = call(648, "tools/call", stop, refusal="browser-stop")
                    require_browser_alive()
                    withheld_handoff = call(722, "tools/call", request("handoff", **handoff),
                                            refusal="browser-handoff")
                    withheld_navigate = call(689, "tools/call",
                                             request("navigate", **nav_target, url=base + "/denied"),
                                             refusal="browser-navigate")
                    withheld_open = call(667, "tools/call", request("open_tab", sessionId=session, url=base + "/denied"),
                                         refusal="browser-open-tab")
                    withheld_shot = call(699, "tools/call", request("screenshot", **tab, fullPage=True),
                                         refusal="browser-screenshot")
                    denied = call(779, "tools/call", download("browser-report/withheld.txt"),
                                  refusal="browser-download")
                    denied_upload = call(769, "tools/call", request("upload", **assignment), refusal="browser-upload")
                    require(retained_uploads() == retained, "Withheld Browser Upload created or removed staging.")
                    withheld_interact = call(673, "tools/call", request("interact", **action), refusal="browser-interact")
                    withheld_wait = call(675, "tools/call", request("interact", **tab, interaction="wait",
                                         state="visible", target=action["target"], timeoutMs=2500), refusal="browser-interact")
                    withheld_snapshot = call(719, "tools/call", request("snapshot", **tab, detail="layout"), refusal="browser-snapshot")
                    require_browser_alive()
                    require(dependencies() == before_dependencies,
                            "The ordinary Browser Interact dependencies changed during withholding.")
                require(dependencies() == before_dependencies,
                        "Restoring the canonical executable altered Browser Interact dependencies.")
            else:
                withheld = withheld_open = withheld_handoff = withheld_navigate = withheld_snapshot = withheld_stop = denied = denied_upload = withheld_shot = withheld_interact = withheld_wait = {}
            require(tabs_witness(727) == before_mask,
                    "The exact same Work, ordered live tabs, AI handoff state or one-click page changed during withholding.")
            for failure in (foreign_interact, denied_user, withheld_interact, withheld_wait):
                require(not any(secret in json.dumps(failure) for secret in
                                (session, base, protected["tabId"], clicked_title, "#fixture-late")),
                        "Refused Browser Interact disclosed the attributed fixture.")
            for failure in (foreign_upload, denied_upload):
                serial = json.dumps(failure)
                require(not any(secret in serial for secret in (session, base, protected["tabId"], upload_name,
                            upload_bytes.decode().strip(), str(staged_file))),
                        "Refused Browser Upload disclosed fixture data.")
            for failure in (wrong, withheld, wrong_open, withheld_open, wrong_handoff, withheld_handoff, wrong_snapshot, withheld_snapshot,
                            foreign_stop, withheld_stop, foreign, denied, foreign_shot, denied_shot, denied_wait, withheld_shot):
                serial = json.dumps(failure)
                require(not any(secret in serial for secret in (session, base, left["tabId"], right["tabId"], protected["tabId"], *titles.values(), generated.decode().strip(), report)),
                        "Refused Browser Tabs disclosed fixture browser data.")
            for failure in (wrong_navigate, withheld_navigate):
                serial = json.dumps(failure)
                require(not any(secret in serial for secret in (session, left["tabId"], right["tabId"], protected["tabId"], base, *titles.values(), generated.decode().strip(), report)),
                        "Refused Browser Navigate disclosed fixture browser data.")
            require(page.visits == ["/first", "/go-second", "/second", "/first", navigate_from, navigate_to, "/fixture.txt"],
                    "Only the exact authorized Browser Open Tab, Navigate and Download may reach the inert listener.")
            info = target.lstat()
            require(stat.S_ISREG(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o600 and info.st_nlink == 1
                    and info.st_size == len(generated) and target.read_bytes() == generated
                    and list(target.parent.iterdir()) == [target],
                    "Browser Download must fetch once, publish once and clean all temporary files.")
            target.unlink()
            target.parent.rmdir()
            require_browser_alive()
            # Debian uses the verified private namespace mask, not a rename.
            # The same unchanged canonical inode is restored before this sole Stop.
            stopped = call(646, "tools/call", stop, canonical=True)["structuredContent"]
            require(stopped.get("ok") is True and stopped.get("status") == "stopped"
                    and stopped.get("workspace") == PROJECT_ALIAS and stopped.get("action") == "stop"
                    and stopped.get("sessionId") == session
                    and not any(key in stopped for key in ("tabs", "profile", "handoff", "ordinal", "closeFailed")),
                    "The installed Browser Stop did not confirm the owned teardown.")
            deadline = time.monotonic() + 5
            owned_proc = Path("/proc") / str(browser_pid)
            while (owned_proc.exists() or tmp_profile.exists()) and time.monotonic() < deadline:
                time.sleep(0.01)
            require(not owned_proc.exists() and not tmp_profile.exists(),
                    "The installed Browser Stop did not reap the process and profile.")
            require(not retained_uploads(), "The closed browser context did not release the staged Upload.")
            upload_path.unlink()
        finally:
            # Normal desktop shutdown remains responsible if a proof failed.
            # Never retry a Stop of uncertain effect.
            page.shutdown()
            server.join()
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_BROWSER_SCREENSHOT_OWNER_LOSS=same-app authenticated denied restored closed", flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_SNAPSHOT_OWNER_LOSS=same-app authenticated denied restored closed", flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_TABS_OWNER_LOSS=same-app authenticated denied restored closed", flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_DOWNLOAD_OWNER_LOSS=single-fetch generated-file denied same-tab restored cleaned", flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_NAVIGATE_OWNER_LOSS=same-app authenticated denied same-tab redacted redirect",
              flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_HANDOFF_OWNER_LOSS=same-app authenticated denied control-unchanged restored closed",
              flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_OPEN_TAB_OWNER_LOSS=same-app authenticated denied no-navigation restored closed",
              flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_RESUME_OWNER_LOSS=same-app authenticated denied handoff-retained restored",
              flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_UPLOAD_OWNER_LOSS=denied retained-late-read context-released", flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_INTERACT_OWNER_LOSS=same-peer-tabs foreign-and-user-denied one-click restored closed", flush=True)
        print("RELAI_INSTALLED_DEB_BROWSER_STOP_OWNER_LOSS=same-app authenticated denied restored reaped", flush=True)


def require_installed_ui_network_result(value, session, work, document_url, entry_url, *, clear):
    require(isinstance(value, dict) and value.get("ok") is True and value.get("action") == "network"
            and value.get("workspace") == PROJECT_ALIAS and value.get("sessionId") == session
            and value.get("work_id", work) == work and value.get("url") == document_url
            and type(value.get("count")) is int and value["count"] == (1 if clear else 0)
            and value.get("cleared") is clear
            and not any(key in value for key in ("consoleEntries", "ordinal", "maxEntries", "clear", "limit")),
            "Installed UI Network did not return the bounded capture from the attributed session.")
    if not clear:
        require("networkEntries" not in value, "Compact HTTP must omit an empty UI Network array.")
        return
    entries = value.get("networkEntries")
    require(isinstance(entries, list) and len(entries) == 1 and isinstance(entries[0], dict)
            and set(entries[0]) == {"at", "type", "method", "statusCode", "url"}
            and isinstance(entries[0]["at"], str)
            and re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3}Z", entries[0]["at"])
            and type(entries[0]["statusCode"]) is int
            and (entries[0]["type"], entries[0]["method"], entries[0]["statusCode"], entries[0]["url"])
            == ("http_error", "GET", 404, entry_url),
            "Installed UI Network did not return the exact sanitized same-origin 404.")


def prove_selected_deb_ui_stop(call, node_pid, owner, work, other):
    # Only a fresh disposable browser owned by this private service. The
    # service chooses the installed Chromium runtime and Playwright temp dir.
    missing_script = "/owned-network.js?synthetic-network-private"
    # Synchronous, same-origin synthetic 404 before Console and DOMContentLoaded.
    network_script = f"const req=new XMLHttpRequest();req.open('GET','{missing_script}',false);req.send();".encode()
    network_hash = base64.b64encode(hashlib.sha256(network_script).digest()).decode("ascii")
    console_script = b"for(let i=1;i<=301;i++) console.log('relai-owned-console-'+i);"
    console_hash = base64.b64encode(hashlib.sha256(console_script).digest()).decode("ascii")

    class InertPage(BaseHTTPRequestHandler):
        def do_GET(self):
            if (self.path not in ("/", "/?navigate=begin", "/?navigate=end", missing_script)
                    or self.client_address[0] != "127.0.0.1"
                    or self.headers.get("Host") != f"127.0.0.1:{self.server.server_port}"):
                self.send_error(404)
                return
            if self.path == missing_script:
                self.server.network_visits += 1
                self.send_response(404)
                self.send_header("Content-Type", "text/plain")
                self.send_header("X-Content-Type-Options", "nosniff")
                self.send_header("Cache-Control", "no-store")
                self.send_header("Connection", "close")
                self.end_headers()
                return
            redirect = self.path == "/?navigate=begin"
            destination = self.path == "/?navigate=end"
            if redirect or destination:
                self.server.navigation_visits.append("redirect" if redirect else "document")
            else:
                self.server.visits += 1
            self.send_response(302 if redirect else 200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            csp = "default-src 'none'; base-uri 'none'"
            if destination:
                csp += f"; script-src 'sha256-{console_hash}' 'sha256-{network_hash}'; connect-src 'self'; img-src data:"
            self.send_header("Content-Security-Policy", csp)
            self.send_header("Cache-Control", "no-store")
            self.send_header("Connection", "close")
            if redirect:
                self.send_header("Location", "/?navigate=end")
            self.end_headers()
            if destination:
                self.wfile.write(b"<!doctype html><title>Owned navigation fixture</title>"
                                 b'<link rel="icon" href="data:,"><main>Private fixture</main><script>'
                                 + network_script + b"</script><script>"
                                 + console_script + b"</script>")
            elif not redirect:
                self.wfile.write("<!doctype html><title>Owned UI fixture</title><main><h1>Owned accessibility Ω</h1><details><summary>Reveal fixture</summary><h2>Interaction confirmed</h2></details><a href=\"/?navigate=begin\">Refusal witness</a><svg aria-hidden=\"true\" width=\"1\" height=\"860\"></svg></main>".encode())

        def log_message(self, *_):
            pass

    require(work and other and work != other, "UI Stop requires two distinct disposable Works.")
    require(Path("/usr/bin/google-chrome").resolve(strict=True) == Path("/opt/google/chrome/google-chrome")
            and Path("/opt/google/chrome/chrome").is_file(),
            "The runner's existing Google Chrome installation is required for the disposable UI session.")
    parent_identity = process_identity(node_pid)
    previous = direct_children(node_pid)
    with ui_launch_observation():
        root = resolve_ui_launch_path(Path(tempfile.gettempdir()))
        root_pin = root.stat()
        profiles = ui_launch_profiles(root)
        chrome_pin = Path("/opt/google/chrome/chrome").stat()
    launch = {"nonce": secrets.token_hex(16)}
    with ThreadingHTTPServer(("127.0.0.1", 0), InertPage) as page:
        page.visits = 0
        page.navigation_visits = []
        page.network_visits = 0
        server = Thread(target=page.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        server.start()
        try:
            start = {"name": "relai_ui", "arguments": {
                "workspace": PROJECT_ALIAS, "work_id": work, "action": "start", "headless": True,
                "host": "127.0.0.1", "port": page.server_port, "route": "/"}}
            def timeout_observation():
                seen = "yes" if page.visits else "no"
                chrome = ui_start_timeout_chrome_status(node_pid, parent_identity, previous)
                print(f"RELAI_INSTALLED_DEB_UI_START_TIMEOUT=inert-document-observed:{seen} "
                      f"owned-chrome-live:{chrome}", flush=True)

            # Otherwise-admissible startup before any session exists; a
            # duplicate/retained outcome cannot stand in for owner refusal.
            denied_start = {**start, "arguments": {**start["arguments"], "width": 1441}}
            call(610, "tools/call", denied_start, admitted=False, ui_proof=True)
            if WITHHELD_OBSERVER_ORIGIN is not None:
                with withheld_deb_owner(node_pid, owner):
                    call(611, "tools/call", denied_start, refusal="ui-start", ui_proof=True)
            require(page.visits == 0 and not owned_ui_browser_children(node_pid, previous)
                    and ui_launch_profiles(root) == profiles,
                    "An unauthenticated or withheld Start opened a disposable session.")
            data = call(521, "tools/call", start, canonical=True, ui_proof=True, ui_start_timeout=timeout_observation, ui_start_launch=launch)["structuredContent"]
            sid = data.get("sessionId")
            require(data.get("ok") is True and data.get("action") == "start"
                    and data.get("workspace") == PROJECT_ALIAS and data.get("work_id", work) == work
                    and data.get("title") == "Owned UI fixture" and data.get("statusCode") == 200
                    and data.get("browserEngine") == "chromium" and data.get("browserProduct") == "Google Chrome"
                    and data.get("url") == f"http://127.0.0.1:{page.server_port}/" and page.visits == 1
                    and re.fullmatch(r"ui_[A-Za-z0-9_-]{32}", sid or ""),
                    "The disposable UI browser did not serve the one inert loopback page.")
            pid, ident, temporary, _ = verify_ui_launch_custody(
                node_pid, parent_identity, previous, root, root_pin, profiles, chrome_pin, sid, launch)
            stop = {"name": "relai_ui", "arguments": {
                "workspace": PROJECT_ALIAS, "work_id": work, "action": "stop", "sessionId": sid}}
            viewport = {"name": "relai_ui", "arguments": {
                **stop["arguments"], "action": "viewport", "width": 901.875, "height": 733.25}}
            ui_snapshot = {"name": "relai_ui", "arguments": {
                **stop["arguments"], "action": "snapshot", "timeoutMs": 2500}}
            reload = {"name": "relai_ui", "arguments": {
                **stop["arguments"], "action": "reload", "timeoutMs": 2500}}
            screenshot = {"name": "relai_ui", "arguments": {
                **stop["arguments"], "action": "screenshot", "fullPage": True}}
            navigate = {"name": "relai_ui", "arguments": {
                **stop["arguments"], "action": "navigate", "route": "/?navigate=begin"}}
            interact = {"name": "relai_ui", "arguments": {
                **stop["arguments"], "action": "interact", "interaction": "click", "timeoutMs": 2500,
                "target": {"by": "text", "value": "Reveal fixture", "exact": True}}}
            refused_click = {"name": "relai_ui", "arguments": {
                **interact["arguments"], "target": {"by": "text", "value": "Refusal witness", "exact": True}}}
            call(628, "tools/call", {**refused_click, "arguments": {**refused_click["arguments"], "work_id": other}}, ui_proof=True)
            require(not page.navigation_visits and page.visits == 1, "Foreign Work interaction reached the page.")
            call(608, "tools/call", {**navigate, "arguments": {**navigate["arguments"], "work_id": other}}, ui_proof=True)
            require(not page.navigation_visits and page.visits == 1, "Foreign Work navigation reached the page.")
            call(598, "tools/call", {**screenshot, "arguments": {**screenshot["arguments"], "work_id": other}}, ui_proof=True)
            require(page.visits == 1, "Foreign Work screenshot reached the page.")
            call(588, "tools/call", {**reload, "arguments": {**reload["arguments"], "work_id": other}}, ui_proof=True)
            require(page.visits == 1, "Foreign Work reload reached the page.")
            call(578, "tools/call", {**ui_snapshot, "arguments": {**ui_snapshot["arguments"], "work_id": other}}, ui_proof=True)
            call(558, "tools/call", {**viewport, "arguments": {**viewport["arguments"], "work_id": other}}, ui_proof=True)
            call(528, "tools/call", stop, admitted=False, ui_proof=True)
            call(523, "tools/call", {**stop, "arguments": {**stop["arguments"], "work_id": other}}, ui_proof=True)
            require(process_identity(pid) == ident and temporary.is_dir(), "Unauthorized Stop closed the UI session.")
            if WITHHELD_OBSERVER_ORIGIN is not None:
                with withheld_deb_owner(node_pid, owner):
                    call(559, "tools/call", viewport, refusal="ui-viewport", ui_proof=True)
                    call(579, "tools/call", ui_snapshot, refusal="ui-snapshot", ui_proof=True)
                    call(589, "tools/call", reload, refusal="ui-reload", ui_proof=True)
                    require(page.visits == 1, "Withheld reload reached the page.")
                    call(599, "tools/call", screenshot, refusal="ui-screenshot", ui_proof=True)
                    require(page.visits == 1, "Withheld screenshot reached the page.")
                    call(629, "tools/call", refused_click, refusal="ui-interact", ui_proof=True)
                    require(not page.navigation_visits and page.visits == 1, "Withheld interaction reached the page.")
                    call(609, "tools/call", navigate, refusal="ui-navigate", ui_proof=True)
                    require(not page.navigation_visits and page.visits == 1, "Withheld navigation reached the page.")
                    call(529, "tools/call", stop, refusal="ui-stop", ui_proof=True)
                require(process_identity(pid) == ident and temporary.is_dir(), "Withheld Stop closed the UI session.")
            resized = call(550, "tools/call", viewport, canonical=True, ui_proof=True)["structuredContent"]
            require(resized.get("ok") is True and resized.get("action") == "viewport"
                    and resized.get("workspace") == PROJECT_ALIAS and resized.get("sessionId") == sid
                    and resized.get("work_id", work) == work and resized.get("url") == data["url"]
                    and resized.get("viewport") == {"width": 901, "height": 733}
                    and not any(key in resized for key in ("ordinal", "width", "height", "closeFailed", "profile", "browserEngine"))
                    and process_identity(pid) == ident and temporary.is_dir(),
                    "UI Viewport did not confirm one measured resize of the exact owned session.")
            clicked = call(620, "tools/call", interact, canonical=True, ui_proof=True)["structuredContent"]
            require(clicked.get("ok") is True and clicked.get("action") == "interact"
                    and clicked.get("workspace") == PROJECT_ALIAS and clicked.get("sessionId") == sid
                    and clicked.get("work_id", work) == work and clicked.get("url") == data["url"]
                    and clicked.get("title") == data["title"]
                    # The normal HTTP connector omits exact input echoes.
                    # Snapshot verifies the click on this exact owned page.
                    and "interaction" not in clicked and "target" not in clicked
                    and not any(key in clicked for key in ("ordinal", "input", "key", "selectValue", "interactionFacts", "state", "timeoutMs"))
                    and page.visits == 1 and not page.navigation_visits and process_identity(pid) == ident and temporary.is_dir(),
                    "UI Interact did not operate the exact owned session.")
            observed = call(570, "tools/call", ui_snapshot, canonical=True, ui_proof=True)["structuredContent"]
            require(observed.get("ok") is True and observed.get("action") == "snapshot" and observed.get("workspace") == PROJECT_ALIAS
                    and observed.get("sessionId") == sid and observed.get("work_id", work) == work
                    and observed.get("title") == data["title"] and observed.get("url") == data["url"]
                    and observed.get("truncated") is False and page.visits == 1
                    and 'heading "Interaction confirmed" [level=2]' in (observed.get("snapshot") or "")
                    and 'heading "Owned accessibility Ω" [level=1]' in (observed.get("snapshot") or "")
                    and not any(key in observed for key in ("ordinal", "units", "maxUnits", "suffix", "profile", "browserEngine"))
                    and process_identity(pid) == ident and temporary.is_dir(),
                    "UI Snapshot did not read the existing attributed page.")
            refreshed = call(580, "tools/call", reload, canonical=True, ui_proof=True)["structuredContent"]
            require(refreshed.get("ok") is True and refreshed.get("action") == "reload"
                    and refreshed.get("workspace") == PROJECT_ALIAS and refreshed.get("sessionId") == sid
                    and refreshed.get("work_id", work) == work and refreshed.get("url") == data["url"]
                    and refreshed.get("title") == data["title"] and refreshed.get("statusCode") == 200 and page.visits == 2
                    and not any(key in refreshed for key in ("ordinal", "profile", "browserEngine", "timeoutMs", "snapshot"))
                    and process_identity(pid) == ident and temporary.is_dir(),
                    "UI Reload did not perform exactly one refresh on the existing attributed page.")
            picture = call(590, "tools/call", screenshot, canonical=True, ui_proof=True)
            shot = picture["structuredContent"]
            parts = [part for part in picture.get("content", ()) if part.get("type") == "image"]
            image = shot.get("image")
            require(shot.get("ok") is True and shot.get("action") == "screenshot"
                    and shot.get("workspace") == PROJECT_ALIAS and shot.get("sessionId") == sid
                    and shot.get("work_id", work) == work and shot.get("url") == data["url"]
                    and shot.get("title") == data["title"] and shot.get("viewport") == {"width": 901, "height": 733}
                    and isinstance(image, dict) and image.get("mimeType") == "image/png"
                    and image.get("fullPage") is True and "data" not in image and len(parts) == 1
                    and parts[0].get("mimeType") == "image/png"
                    and isinstance(parts[0].get("data"), str) and len(parts[0]["data"]) <= 128 * 1024
                    and not any(key in shot for key in ("ordinal", "profile", "browserEngine"))
                    and page.visits == 2 and process_identity(pid) == ident and temporary.is_dir(),
                    "UI Screenshot did not capture the existing owned page as one MCP image.")
            try:
                png = base64.b64decode(parts[0]["data"], validate=True)
            except ValueError:
                raise RuntimeError("UI Screenshot did not return a valid fixture image.") from None
            require(len(png) >= 24 and len(png) == image.get("bytes")
                    and png[:16] == b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"
                    and int.from_bytes(png[16:20], "big") == image.get("width") == 901
                    and int.from_bytes(png[20:24], "big") == image.get("height")
                    and image["height"] >= 860,
                    "The actual UI PNG geometry did not match the owned full-page capture.")
            navigated = call(600, "tools/call", navigate, canonical=True, ui_proof=True)["structuredContent"]
            require(navigated.get("ok") is True and navigated.get("action") == "navigate"
                    and navigated.get("workspace") == PROJECT_ALIAS and navigated.get("sessionId") == sid
                    and navigated.get("work_id", work) == work and navigated.get("url") == data["url"] + "?[redacted]"
                    and navigated.get("title") == "Owned navigation fixture" and navigated.get("statusCode") == 200
                    and not any(key in navigated for key in ("ordinal", "profile", "browserEngine", "route",
                                                            "routeFacts", "timeoutMs", "image"))
                    and page.visits == 2 and page.navigation_visits == ["redirect", "document"]
                    and process_identity(pid) == ident and temporary.is_dir(),
                    "UI Navigate did not follow exactly one same-origin redirect on the existing attributed page.")
            console = {"name": "relai_ui", "arguments": {
                **stop["arguments"], "action": "console", "maxEntries": 2.75, "clear": True}}
            call(635, "tools/call", console, admitted=False, ui_proof=True)
            foreign_console = {**console, "arguments": {**console["arguments"], "work_id": other}}
            call(636, "tools/call", foreign_console, ui_proof=True)
            if WITHHELD_OBSERVER_ORIGIN is not None:
                with withheld_deb_owner(node_pid, owner):
                    call(637, "tools/call", console, refusal="ui-console", ui_proof=True)
            logs = call(632, "tools/call", console, canonical=True, ui_proof=True)["structuredContent"]
            observe_console = {**console, "arguments": {**console["arguments"], "clear": False}}
            empty = call(633, "tools/call", observe_console, canonical=True, ui_proof=True)["structuredContent"]
            for output, count, cleared in ((logs, 2, True), (empty, 0, False)):
                require(output.get("ok") is True and output.get("action") == "console"
                        and output.get("workspace") == PROJECT_ALIAS and output.get("sessionId") == sid
                        and output.get("work_id", work) == work and output.get("url") == navigated["url"]
                        and output.get("count") == count and output.get("cleared") is cleared
                        and not any(key in output for key in ("ordinal", "limit", "maxEntries", "profile", "browserEngine")),
                        "UI Console did not confirm the bounded read and clear on the exact owned session.")
            # The compact HTTP connector omits empty arrays, not the zero
            # count or false clear flag. The first call still proves real data.
            require(isinstance(logs.get("consoleEntries"), list) and len(logs["consoleEntries"]) == 2
                    and [(entry.get("type"), entry.get("text"), entry.get("url")) for entry in logs["consoleEntries"]]
                    == [("log", f"relai-owned-console-{i}", navigated["url"]) for i in (300, 301)]
                    and all(isinstance(entry.get("at"), str) and entry["at"].endswith("Z")
                            for entry in logs["consoleEntries"])
                    and "consoleEntries" not in empty and page.visits == 2
                    and page.navigation_visits == ["redirect", "document"]
                    and process_identity(pid) == ident and temporary.is_dir(),
                    "UI Console lost the seeded ordered tail or failed to clear the whole queue.")
            network = {"name": "relai_ui", "arguments": {
                **stop["arguments"], "action": "network", "maxEntries": 1.75, "clear": True}}
            call(638, "tools/call", {**network, "arguments": {**network["arguments"], "work_id": other}}, ui_proof=True)
            if WITHHELD_OBSERVER_ORIGIN is not None:
                with withheld_deb_owner(node_pid, owner):
                    call(639, "tools/call", network, refusal="ui-network", ui_proof=True)
            entry_url = f"http://127.0.0.1:{page.server_port}/owned-network.js?[redacted]"
            require(page.network_visits == 1, "Network fixture missed the exact same-origin 404.")
            nonempty = call(630, "tools/call", network, canonical=True, ui_proof=True)["structuredContent"]
            no_clear = {**network, "arguments": {**network["arguments"], "clear": False}}
            empty = call(631, "tools/call", no_clear, canonical=True, ui_proof=True)["structuredContent"]
            for capture, clear in ((nonempty, True), (empty, False)):
                require_installed_ui_network_result(capture, sid, work, navigated["url"], entry_url, clear=clear)
                require(page.network_visits == 1 and page.navigation_visits == ["redirect", "document"]
                        and page.visits == 2 and process_identity(pid) == ident and temporary.is_dir(),
                        "Reading UI Network modified or left the exact attributed page.")
        finally:
            page.shutdown()
            server.join()

    result = call(520, "tools/call", stop, canonical=True, ui_proof=True)["structuredContent"]
    require(result.get("ok") is True and result.get("workspace") == PROJECT_ALIAS and result.get("action") == "stop"
            and result.get("status") == "stopped" and result.get("sessionId") == sid
            and result.get("work_id", work) == work
            and not any(key in result for key in ("ordinal", "closeFailed", "url", "profile", "browserEngine")),
            "UI Stop did not confirm the exact attributed session.")
    deadline = time.monotonic() + 5
    while (Path(f"/proc/{pid}").exists() or temporary.exists()) and time.monotonic() < deadline:
        time.sleep(0.01)
    require(not Path(f"/proc/{pid}").exists() and not temporary.exists(),
            "UI Stop did not reap the owned browser and temporary profile.")
    call(524, "tools/call", stop, ui_proof=True)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_UI_START_OWNER_LOSS=same-app authenticated denied restored launched", flush=True)
        print("RELAI_INSTALLED_DEB_UI_VIEWPORT_OWNER_LOSS=same-app authenticated denied restored measured", flush=True)
        print("RELAI_INSTALLED_DEB_UI_INTERACT_OWNER_LOSS=same-app authenticated denied restored disclosure", flush=True)
        print("RELAI_INSTALLED_DEB_UI_NAVIGATE_OWNER_LOSS=same-app authenticated denied restored redirected", flush=True)
        print("RELAI_INSTALLED_DEB_UI_CONSOLE_OWNER_LOSS=same-app authenticated denied restored bounded-tail cleared-empty", flush=True)
        print("RELAI_INSTALLED_DEB_UI_NETWORK_OWNER_LOSS=same-app authenticated denied restored redacted cleared", flush=True)
        print("RELAI_INSTALLED_DEB_UI_SCREENSHOT_OWNER_LOSS=same-app authenticated denied restored captured", flush=True)
        print("RELAI_INSTALLED_DEB_UI_RELOAD_OWNER_LOSS=same-app authenticated denied restored refreshed", flush=True)
        print("RELAI_INSTALLED_DEB_UI_SNAPSHOT_OWNER_LOSS=same-app authenticated denied restored observed", flush=True)
        print("RELAI_INSTALLED_DEB_UI_STOP_OWNER_LOSS=same-app authenticated denied restored reaped", flush=True)


def installed_workspace_queue(archive_extract):
    records = {}
    for relative, limit in (("relai-service-runtime.json", 4 * 1024 * 1024),
                            (QUEUE_MODULE, 4096), (QUEUE_WASM, 64 * 1024)):
        installed = SERVICE_ROOT / relative
        archived = archive_extract / installed.relative_to("/")
        info, other = installed.lstat(), archived.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and info.st_nlink == 1
                and not info.st_mode & 0o133 and installed.resolve(strict=True) == installed
                and stat.S_ISREG(other.st_mode) and info.st_size == other.st_size
                and 0 < info.st_size <= limit,
                "The installed Workspace Queue is outside its exact Debian archive seal.")
        data = installed.read_bytes()
        require(data == archived.read_bytes() and len(data) == info.st_size,
                "The installed Workspace Queue differs from the exact Debian archive.")
        records[relative] = data
    receipt = json.loads(records["relai-service-runtime.json"])
    require(receipt.get("schemaVersion") == 1 and receipt.get("packageIdentity") == "com.relai.mcp"
            and receipt.get("platform") == "linux" and receipt.get("arch") == "x64"
            and isinstance(receipt.get("files"), list), "The installed Workspace Queue has no valid receipt.")
    for relative in (QUEUE_MODULE, QUEUE_WASM):
        value = records[relative]
        require([row for row in receipt["files"] if isinstance(row, dict) and row.get("path") == relative] == [
                    {"path": relative, "bytes": len(value), "sha256": hashlib.sha256(value).hexdigest(),
                     "executable": False}], "The installed Workspace Queue differs from its receipt.")
    asset = records[QUEUE_WASM]
    sha = hashlib.sha256(asset).hexdigest()
    declaration = (b"import { createWorkspaceQueueState as native } from './nativeWorkspaceQueueState.js';\n"
                   b"export function createWorkspaceQueueState() { return native('" + sha.encode() + b"'); }\n")
    require(asset.startswith(b"\0asm\1\0\0\0") and records[QUEUE_MODULE] == declaration,
            "The normal Debian scheduler must use only its digest-pinned Rust queue.")
    return sha


def installed_mutation_health(archive_extract):
    packager = runpy.run_path(str(Path(__file__).with_name("package-native-desktop-linux.py")))
    archived_root = archive_extract / SERVICE_ROOT.relative_to("/")
    owner, artifact = packager["MUTATION_HEALTH_MODULE"], packager["MUTATION_HEALTH_WASM"]
    files = (("relai-service-runtime.json", 4 * 1024 * 1024), (owner, 4096), (artifact, 256 * 1024),
             (packager["MUTATION_HEALTH_LOADER"], 32768))
    for relative, limit in files:
        installed, archived = SERVICE_ROOT / relative, archived_root / relative
        info, other = installed.lstat(), archived.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and info.st_nlink == 1
                and not info.st_mode & 0o133 and installed.resolve(strict=True) == installed
                and stat.S_ISREG(other.st_mode) and archived.resolve(strict=True) == archived
                and 0 < info.st_size == other.st_size <= limit and installed.read_bytes() == archived.read_bytes(),
                "The installed mutation health owner differs from the exact Debian archive.")
    return packager["verify_released_mutation_health_payload"](
        SERVICE_ROOT, (archived_root / owner).read_bytes(), (archived_root / artifact).read_bytes())


def installed_system_git_version(home, archive_extract):
    packager = runpy.run_path(str(Path(__file__).with_name("package-native-desktop-linux.py")))
    archived_root = archive_extract / SERVICE_ROOT.relative_to("/")
    binary, manifest = packager["SYSTEM_GIT_PROBE_BINARY"], packager["SYSTEM_GIT_PROBE_RECEIPT"]
    owner, adapter = packager["SYSTEM_GIT_VERSION_MODULE"], packager["SYSTEM_GIT_VERSION_ADAPTER"]
    files = ((owner, 4096), (adapter, 8192), (binary, 8 * 1024 * 1024), (manifest, 512))
    for relative, cap in files:
        installed, archived = SERVICE_ROOT / relative, archived_root / relative
        info, other = installed.lstat(), archived.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and info.st_nlink == 1
                and not info.st_mode & 0o022 and installed.resolve(strict=True) == installed
                and stat.S_ISREG(other.st_mode) and archived.resolve(strict=True) == archived
                and 0 < info.st_size == other.st_size <= cap and installed.read_bytes() == archived.read_bytes(),
                "The installed fixed system Git version owner differs from the exact Debian archive.")
    inputs = (archived_root / binary).read_bytes(), (archived_root / manifest).read_bytes()
    digest = packager["verify_released_system_git_version_payload"](archived_root, *inputs)["sha256"]
    require(packager["verify_released_system_git_version_payload"](SERVICE_ROOT, *inputs)["sha256"] == digest,
            "The installed fixed Git version ownership was not bound to the archive.")

    # Exercise the measured installed selector with the native helper absent,
    # without touching installed resources or adding a second HTTP listener.
    with tempfile.TemporaryDirectory(prefix="system-git-withheld-", dir=home) as temporary:
        root = Path(temporary)
        for relative in (owner, adapter):
            target = root / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            with target.open("xb") as out:
                out.write((SERVICE_ROOT / relative).read_bytes())
        (root / "package.json").write_text('{"type":"module"}\n', encoding="utf-8")
        probe = subprocess.run([SERVICE_NODE, "--input-type=module", "--eval", """
import assert from 'node:assert/strict';
import { diagnosticsGitVersion } from './src/core/diagnosticsGitVersionOwner.js';
let calls = 0;
const configured = async () => { calls++; return 'configured'; };
await assert.rejects(diagnosticsGitVersion('/usr/bin/git', configured),
  {message:'Packaged system Git version check is unavailable.'});
assert.equal(calls,0);
assert.equal(await diagnosticsGitVersion('/opt/fixture/custom-git', configured),'configured');
assert.equal(calls,1);
"""], cwd=root, env={"HOME": str(root), "TMPDIR": str(root), "LC_ALL": "C.UTF-8"},
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=8)
        require(probe.returncode == 0, "The installed fixed Git version owner used an alternate effect.")
    return digest


def mutation_health_dashboard_observer(token, dashboard_tools):
    require(re.fullmatch(r"[A-Za-z0-9_-]{32,256}", token), "Invalid private dashboard fixture credential.")

    def get(route, cookie=None):
        headers = {"Accept": "application/json", "Connection": "close"}
        if cookie is not None:
            headers["Cookie"] = cookie
        with closing(HTTPConnection(LOOPBACK, SERVICE_PORT, timeout=5)) as connection:
            connection.request("GET", route, headers=headers)
            response = connection.getresponse()
            body = response.read(1024 * 1024 + 1)
            require(len(body) <= 1024 * 1024, "Oversized mutation health dashboard fixture response.")
            return response.status, response.headers.get_all("Set-Cookie", []), body

    status, cookies, _ = get("/dashboard?token=" + token)
    sessions = [value.split(";", 1)[0] for value in cookies
                if re.fullmatch(r"relai_dashboard_session=[A-Za-z0-9_-]{43}", value.split(";", 1)[0])]
    require(status == 200 and len(sessions) == 1, "The normal app service did not issue a dashboard session.")

    # Unlike MCP tools/list this is a browser-cookie endpoint. Its ordered
    # profile, permission and action metadata does not depend on a workspace.
    for route, cookie in (("/api/tools", None), ("/api/tools?token=" + token, None),
                          ("/api/tools", "relai_dashboard_session=" + "A" * 43)):
        status, issued, _ = get(route, cookie)
        require(status == 401 and not issued, "The Dashboard catalog admitted an invalid browser session.")
    status, _ = local_service_request("GET", "/api/tools", token=token)
    require(status == 401, "The Dashboard catalog accepted an MCP Bearer instead of a browser session.")
    for route in ("/api/tools", "/api/tools?workspace=" + PROJECT_ALIAS):
        status, issued, body = get(route, sessions[0])
        require(status == 200 and body == dashboard_tools + b"\n" and issued == cookies,
                "The app-owned Dashboard changed its ordered tool metadata or browser session.")

    # Monaco browser data is public static content on the same listener.
    # Exercise the real loader and worker URLs without changing their auth.
    monaco = SERVICE_ROOT / "node_modules/monaco-editor"
    require(not any(os.path.lexists(monaco / directory) for directory in ("dev", "esm")),
            "The ordinary Debian package retained an unused Monaco build tree.")
    for asset in ("loader.js", "editor/editor.main.js", "editor/editor.worker.js",
                  "language/css/css.worker.js", "language/html/html.worker.js",
                  "language/json/json.worker.js", "language/typescript/ts.worker.js"):
        source = monaco / "min/vs" / asset
        require(source.is_file() and source.resolve(strict=True) == source
                and 0 < source.stat().st_size <= 16 * 1024 * 1024,
                "The ordinary Debian package is missing a bounded Monaco browser asset.")
        expected = source.read_bytes()
        with closing(HTTPConnection(LOOPBACK, SERVICE_PORT, timeout=5)) as connection:
            connection.request("GET", "/vendor/monaco/" + asset, headers={"Connection": "close"})
            response = connection.getresponse()
            require(response.status == 200
                    and response.headers.get("Content-Type") == "application/javascript; charset=utf-8"
                    and response.headers.get("Cache-Control") == "private, max-age=60"
                    and response.read(len(expected) + 1) == expected,
                    "The installed dashboard changed the public Monaco asset contract.")

    routes = ("/api/dashboard/v10?limit=1", "/api/diagnostics?workspace=" + PROJECT_ALIAS)
    system_git_version = subprocess.check_output(["/usr/bin/git", "--version"], env={"LC_ALL": "C"},
                                                timeout=5, text=True).strip()
    require(re.fullmatch(r"git version [0-9][^\\r\\n\\0]{0,250}", system_git_version),
            "The hosted fixture does not have its fixed system Git executable.")

    def inspect():
        with ThreadPoolExecutor(max_workers=2) as executor:
            responses = list(executor.map(lambda route: get(route, sessions[0]), routes))
        require(all(status == 200 for status, _, _ in responses), "An authenticated mutation health view failed.")
        dashboard, diagnostics = [json.loads(body) for _, _, body in responses]
        identity = dashboard["runtime"]["buildIdentity"]
        parity = dashboard["runtimeCompatibility"]["sourceParity"]
        require(identity["state"] == "unavailable"
                and all(identity[key] is None for key in ("buildId", "sourceRevision", "sourceFingerprint",
                                                         "dirty", "builtAt", "provenanceSchemaVersion"))
                and datetime.fromisoformat(identity["startedAt"]).tzinfo == timezone.utc
                and isinstance(identity["schemaDigest"], str) and identity["schemaDigest"]
                and parity["status"] == "unknown" and parity["verified"] is False,
                "The authenticated Debian Dashboard changed its unrecorded build or inferred source parity.")
        workspace = [row for row in dashboard.get("health", {}).get("workspaces", [])
                     if row.get("alias") == PROJECT_ALIAS]
        require(len(workspace) == 1 and "mutationBlock" in workspace[0] and workspace[0]["mutationBlock"] is None
                and diagnostics.get("scope", {}).get("workspace") == PROJECT_ALIAS
                and isinstance(diagnostics.get("findings"), list)
                and not any(row.get("code") == "workspace_mutation_blocked" for row in diagnostics["findings"]),
                "The app service did not recognize its own current mutation custody.")
        git = [row for row in diagnostics.get("checks", []) if row.get("id") == "git-cli"]
        require(git == [{"id": "git-cli", "title": "Git CLI", "status": "Passed", "detail": system_git_version}],
                "The real authenticated Diagnostics route did not return the fixed system Git version.")

    require(all(get(route)[0] == 401 for route in routes),
            "A mutation health view accepted an unauthenticated request.")
    inspect()  # Warm the same normal routes before the finite admitted guest.
    return inspect


def observe_installed_live_mutation(health, first, controller, home):
    # Same private profile and exact controller already pinned by the queue
    # fixture. This is observational only: don't modify its durable record.
    inventory = home / ".rel-ai-mcp/active-mutations-v3"
    directories = list(inventory.iterdir())
    require(0 < len(directories) <= 32 and inventory.resolve(strict=True) == inventory,
            "Invalid disposable mutation inventory.")
    custody = []
    for directory in directories:
        require(re.fullmatch(r"[a-f0-9]{64}", directory.name) and directory.is_dir()
                and directory.resolve(strict=True) == directory, "Invalid disposable mutation authority.")
        entries = list(directory.iterdir())
        require(len(entries) <= 128, "Oversized disposable mutation fixture inventory.")
        for file in entries:
            if file.suffix != ".json":
                continue
            info = file.lstat()
            require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and 0 < info.st_size <= 65536,
                    "Invalid disposable mutation record.")
            body = file.read_bytes()
            row = json.loads(body)
            if (row.get("schemaVersion"), row.get("workspace"), row.get("taskId"), row.get("pid"), row.get("phase")) == (
                    3, PROJECT_ALIAS, first, controller, "active"):
                custody.append((file, info, body))
    require(len(custody) == 1, "The pinned controller must have one live durable record.")
    file, info, original = custody[0]
    health()
    require(os.path.samestat(info, file.lstat()) and file.read_bytes() == original,
            "Authenticated dashboard or diagnostics changed the live mutation record.")


def prove_workspace_queue_calls(node_pid, token, project, owner, home, dashboard_tools):
    node_identity = process_identity(node_pid)
    ids = iter(range(2000, 3000))
    meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "native-installed-fixture", "version": "1.0.0"},
            "io.modelcontextprotocol/clientCapabilities": {}}

    def call(tool, arguments):
        probe = next(ids)
        payload = {"jsonrpc": "2.0", "id": probe, "method": "tools/call",
                   "params": {"name": tool, "arguments": arguments, "_meta": meta}}
        require(process_identity(node_pid) == node_identity, "The queue proof lost its original app-owned service.")
        status, body = local_service_request("POST", "/mcp", token=token, payload=payload)
        require(action_child_reply_shape(status, body, probe) == "tool-success",
                "The ordinary installed queue fixture call was refused.")
        if not body.startswith(b"{"):
            body = next(line[5:].strip() for line in body.splitlines() if line.startswith(b"data:"))
        return json.loads(body)["result"]["structuredContent"]

    def work(scope, action, **fields):
        return call("relai_work", {"workspace": scope, "action": action, **fields})

    def begin(scope):
        value = work(scope, "begin", mode="normal", bootstrap="none", title="Disposable workspace queue",
                     objective="Measure one installed queue turn.",
                     steps=[{"id": "fixture", "title": "Observe the installed queue", "status": "pending"}])
        task = value.get("work_id", "")
        require(re.fullmatch(r"[a-f0-9-]{36}", task), "The queue fixture did not get its own Work identity.")
        return task

    def execute(scope, task, source):
        value = call("relai_exec", {"workspace": scope, "work_id": task, "executable": str(SERVICE_NODE),
                                    "argv": ["-e", source]})
        operation = value.get("operationId", "")
        require(value.get("status") == "running" and re.fullmatch(r"fallback_[A-Za-z0-9_-]{20,160}", operation),
                "The queue fixture did not retain its original installed operation.")
        return operation

    def result(scope, task, operation):
        row = work(scope, "result", work_id=task, operationId=operation, waitMs=0,
                   maxResponseBytes=65536).get("backgroundOperation", {})
        require((row.get("workspace"), row.get("work_id"), row.get("operationId")) == (scope, task, operation),
                "The installed queue proof received a different operation receipt.")
        return row

    def until(observe, valid, message):
        until_at = time.monotonic() + 6
        while time.monotonic() < until_at:
            value = observe()
            if valid(value):
                return value
            time.sleep(0.02)
        raise RuntimeError(message)

    entered, released, finished, forbidden = (
        project / ("installed-queue-" + label) for label in ("entered", "release", "finished", "cancelled-effect"))
    require(not any(os.path.lexists(file) for file in (entered, released, finished, forbidden)),
            "Workspace Queue proof must use only fresh disposable files.")
    source = "".join((
        "const f=require('node:fs');",
        f"f.writeFileSync({json.dumps(entered.name + '.tmp')},JSON.stringify([process.pid,process.ppid]),{{flag:'wx',mode:0o600}});",
        f"f.renameSync({json.dumps(entered.name + '.tmp')},{json.dumps(entered.name)});",
        "const until=process.hrtime.bigint()+30000000000n;",
        f"const timer=setInterval(()=>{{if(f.existsSync({json.dumps(released.name)})){{",
        f"f.writeFileSync({json.dumps(finished.name)},'',{{flag:'wx',mode:0o600}});clearInterval(timer);}}",
        "else if(process.hrtime.bigint()>=until)process.exit(2);},15);",
    ))
    health = mutation_health_dashboard_observer(token, dashboard_tools)
    first, second = begin(PROJECT_ALIAS), begin(QUEUE_ALIAS)
    require(first != second, "The two aliases must use distinct disposable Work identities.")
    try:
        held = execute(PROJECT_ALIAS, first, source)
        until(entered.is_file, bool, "The finite installed queue producer did not enter.")
        require(0 < entered.stat().st_size <= 100, "Invalid finite queue guest observation.")
        guest, controller = json.loads(entered.read_bytes())
        require(all(type(pid) is int and pid > 1 for pid in (guest, controller)),
                "Invalid finite queue producer identity.")
        guest_id, controller_id = process_identity(guest), process_identity(controller)
        require(guest_id[0] == controller and controller_id[0] == node_pid
                and os.path.samefile(f"/proc/{guest}/exe", SERVICE_NODE),
                "The installed queue guest did not belong to the app's canonical controller.")
        pin, sha = owner
        with Path(f"/proc/{controller}/exe").open("rb") as executable:
            live = os.fstat(executable.fileno())
            require((live.st_dev, live.st_ino, live.st_size) == (pin.st_dev, pin.st_ino, pin.st_size)
                    and hashlib.file_digest(executable, "sha256").hexdigest() == sha,
                    "The held queue controller differed from the installed canonical executable.")
        observe_installed_live_mutation(health, first, controller, home)
        require(process_identity(node_pid) == node_identity and process_identity(guest) == guest_id
                and process_identity(controller) == controller_id,
                "Mutation health did not preserve the same live app-owned producer.")

        waiting = execute(QUEUE_ALIAS, second,
                          f"require('node:fs').writeFileSync({json.dumps(forbidden.name)},'',{{flag:'wx',mode:0o600}});")
        row = until(lambda: result(QUEUE_ALIAS, second, waiting),
                    lambda value: value.get("status") == "running"
                    and (value.get("timeline", {}).get("phase"), value.get("timeline", {}).get("queuePosition")) == ("queued", 1),
                    "Public Work Result did not witness the installed cross-alias queue slot.")
        require(row["timeline"].get("executed") is False
                and not any(phase.get("phase") in ("admitted", "running") for phase in row["timeline"].get("phases", []))
                and not released.exists() and not forbidden.exists(),
                "The cross-alias writer entered before its admitted peer finished.")
        cancellation = work(QUEUE_ALIAS, "cancel", work_id=second, reason="Cancel the disposable queued turn.")
        require(cancellation.get("status") in ("cancelling", "cancelled"),
                "The installed queued writer did not accept its own Work cancellation.")
        row = until(lambda: result(QUEUE_ALIAS, second, waiting),
                    lambda value: value.get("status") == "cancelled", "The queued installed mutation did not cancel.")
        require(row.get("timeline", {}).get("executed") is False and not released.exists() and not forbidden.exists()
                and process_identity(guest) == guest_id and process_identity(controller) == controller_id,
                "The revoked writer executed or the original admitted producer lost custody.")
    finally:
        # A bounded guest observes this test file even when a later assertion fails.
        released.touch(mode=0o600, exist_ok=False)

    completed = until(lambda: result(PROJECT_ALIAS, first, held),
                      lambda value: value.get("status") == "completed" and value.get("resultAvailable") is True,
                      "The admitted installed writer did not drain after release.")
    require(completed.get("timeline", {}).get("executed") is True and finished.is_file()
            and not forbidden.exists() and process_identity(node_pid) == node_identity,
            "The ordinary queue did not preserve the admitted writer's successful outcome.")
    until(lambda: not Path(f"/proc/{controller}").exists() and not Path(f"/proc/{guest}").exists(), bool,
          "The installed queue fixture left a controller or guest unreaped.")


@contextmanager
def disposable_workspace_queue_alias(home, env, project, lifecycle):
    # Leave the traced fresh/upgrade fixtures exactly as seeded. Only the
    # separately launched queue owner may see the second, same-root alias.
    fresh = (lifecycle == "fresh" and home.name.startswith("relai-ci-installed-")
             and project == home / "isolated-project")
    saved = (lifecycle == "upgrade" and home.name == "home"
             and home.parent.name.startswith("relai-linux-deb-proof-")
             and project == home.parent / "saved-project")
    state = home / ".rel-ai-mcp"
    file = state / "config.json"
    info = file.lstat()
    require((fresh or saved) and home != Path.home() and env.get("HOME") == str(home)
            and home.resolve(strict=True) == home and home.stat().st_uid == os.geteuid()
            and stat.S_IMODE(home.stat().st_mode) == 0o700
            and project.resolve(strict=True) == project and project.stat().st_uid == os.geteuid()
            and file.resolve(strict=True) == file and stat.S_ISREG(info.st_mode)
            and info.st_nlink == 1 and info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o600,
            "The queue proof requires the original private fresh or upgraded fixture.")
    original = file.read_bytes()
    config = json.loads(original)
    require(config == {"version": 7, "workspaces": {PROJECT_ALIAS: {"path": str(project)}}, **(
                {"projectAccess": {"directFilesystem": True}} if fresh else
                {"stateDir": str(state), "telemetry": {"usageReportingEnabled": False,
                                                      "diagnosticsEnabled": False, "endpoint": ""}})},
            "The queue proof requires the unmodified single-workspace synthetic profile.")
    require_service_port_closed()
    config["workspaces"][QUEUE_ALIAS] = {"path": str(project)}
    with tempfile.TemporaryDirectory(dir=home) as staging:
        backup, temporary = Path(staging) / "original", Path(staging) / "queue"
        temporary.write_bytes(json.dumps(config).encode())
        temporary.chmod(0o600)
        os.link(file, backup)
        try:
            os.replace(temporary, file)
            yield
        finally:
            os.replace(backup, file)
            restored = file.lstat()
            require(os.path.samestat(info, restored) and restored.st_nlink == 1
                    and restored.st_mode == info.st_mode and file.read_bytes() == original,
                    "The queue proof did not restore the exact synthetic profile.")


def installed_local_bearer(archive_extract):
    # Compare the actual app resources to the same independently extracted .deb
    # used by the existing release-installed ownership gates.
    packager = runpy.run_path(str(Path(__file__).with_name("package-native-desktop-linux.py")))
    archived_root = archive_extract / SERVICE_ROOT.relative_to("/")
    entries = (("relai-service-runtime.json", 4 * 1024 * 1024),
               (packager["LOCAL_BEARER_MODULE"], 4096), (packager["LOCAL_BEARER_CORE"], 4096),
               (packager["LOCAL_BEARER_WASM"], 64 * 1024), ("src/bridge/packagedProjection.js", 8192))
    for relative, cap in entries:
        installed, archived = SERVICE_ROOT / relative, archived_root / relative
        info, other = installed.lstat(), archived.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and info.st_nlink == 1
                and not info.st_mode & 0o133 and installed.resolve(strict=True) == installed
                and stat.S_ISREG(other.st_mode) and archived.resolve(strict=True) == archived
                and 0 < info.st_size == other.st_size <= cap and installed.read_bytes() == archived.read_bytes(),
                "The installed local Bearer owner differs from the exact Debian archive.")
    verify = packager["verify_released_local_bearer_payload"]
    require(not os.path.lexists(SERVICE_ROOT / "src/http/nativeConfiguredLocalBearer.js"),
            "The Debian service retained the old local Bearer adapter path.")
    return verify(archived_root)


def prove_installed_bearer_loader(home):
    # Never touch installed paths or the saved credential. In a private copy
    # of just the authenticated module closure, use the exact bundled Node
    # and existing loader to exercise withheld and changed asset controls.
    with tempfile.TemporaryDirectory(prefix="bearer-owner-", dir=home) as tmp:
        root = Path(tmp)
        for relative in ("src/http/configuredLocalBearerOwner.js", "src/core/nativeConfiguredLocalBearer.js",
                         "src/bridge/packagedProjection.js", "bin/relai-native/local-mcp-bearer/project.wasm"):
            target = root / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            with target.open("xb") as output:
                output.write((SERVICE_ROOT / relative).read_bytes())
        (root / "package.json").write_text('{"type":"module"}\n', encoding="utf-8")
        probe = subprocess.run([SERVICE_NODE, "--input-type=module", "-e", """
import assert from 'node:assert/strict';
import {randomBytes} from 'node:crypto';
import fs from 'node:fs';
import {PACKAGED_CONFIGURED_LOCAL_BEARER,createConfiguredLocalBearerVerifier} from './src/http/configuredLocalBearerOwner.js';
const asset='bin/relai-native/local-mcp-bearer/project.wasm';
const expected=fs.readFileSync(asset), offered=randomBytes(32).toString('base64url');
assert.equal(PACKAGED_CONFIGURED_LOCAL_BEARER,true);
const verify=createConfiguredLocalBearerVerifier(offered);
assert.equal(verify('Bearer '+offered),'local_admin');
assert.equal(verify('Bearer '+offered+'x'),null);
const refuse=()=>assert.throws(()=>createConfiguredLocalBearerVerifier(offered),{message:'Installed local MCP bearer owner unavailable.'});
fs.unlinkSync(asset);
refuse();
const changed=Buffer.concat([expected,Buffer.from([0,1,0])]);
assert.equal(WebAssembly.validate(changed),true);
fs.writeFileSync(asset,changed,{flag:'wx',mode:0o600});
refuse();
process.stdout.write('withheld-and-changed-refused');
"""], cwd=root, env={"HOME": str(root), "TMPDIR": str(root), "LC_ALL": "C.UTF-8"},
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=8)
        require(probe.returncode == 0 and probe.stdout == b"withheld-and-changed-refused",
                "The exact installed local Bearer loader did not refuse withheld and changed owners.")


def prove_installed_local_bearer_requests(node_pid, token):
    identity = process_identity(node_pid)
    args = Path(f"/proc/{node_pid}/cmdline").read_bytes().rstrip(b"\0").split(b"\0")[1:]
    require(args == [os.fsencode(SERVICE_ENTRY), b"--host", b"127.0.0.1", b"--no-profile-write"],
            "The local Bearer proof requires the ordinary standalone loopback service.")
    probe = 3100
    payload = {"jsonrpc": "2.0", "id": probe, "method": "tools/call", "params": {
        "name": "relai_read", "arguments": {"paths": False}, "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "native-installed-fixture", "version": "1.0.0"},
            "io.modelcontextprotocol/clientCapabilities": {},
        }}}
    wrong = token + "x"
    for offered in (None, "", wrong):
        status, body = local_service_request("POST", "/mcp", token=offered, payload=payload)
        require(status == 401 and "result" not in json.loads(body),
                "An unadmitted local Bearer reached the installed SDK action.")
    status, body = local_service_request("POST", "/mcp", token=token, payload=payload)
    require(status == 200, "The valid local Bearer did not reach exact installed SDK validation.")
    if not body.startswith(b"{"):
        frames = [line[5:].strip() for line in body.splitlines() if line.startswith(b"data:")]
        require(len(frames) == 1, "Expected one local Bearer validation response.")
        body = frames[0]
    reply = json.loads(body)
    result = reply.get("result", {})
    validation = result.get("structuredContent", {})
    require(reply.get("id") == probe and result.get("isError") is True
            and validation.get("errorCode") == "INVALID_TOOL_ARGUMENTS"
            and [issue["field"] for issue in validation.get("validation", {}).get("issues", [])] == ["paths"]
            and not validation.get("items") and not (validation.get("timeline") or {}).get("executed"),
            "The admitted local request did not preserve SDK validation before effect.")
    for offered, expected in ((wrong, 401), (token, 405)):
        status, _ = local_service_request("GET", "/mcp", token=offered)
        require(status == expected, "The installed local Bearer changed authentication before method handling.")
    require(process_identity(node_pid) == identity,
            "The local Bearer proof replaced the original app-owned service.")


def installed_public_catalog(home, archive_extract):
    packager = runpy.run_path(str(Path(__file__).with_name("package-native-desktop-linux.py")))
    archived_root = archive_extract / SERVICE_ROOT.relative_to("/")
    selected = packager["PUBLIC_CATALOG_MODULE"], packager["PUBLIC_CATALOG_WASM"]
    dashboard = packager["DASHBOARD_CATALOG_MODULE"], packager["DASHBOARD_CATALOG_WASM"]
    for relative, cap in ((selected[0], 4096), (selected[1], 128 * 1024),
                          (dashboard[0], 4096), (dashboard[1], 128 * 1024),
                          ("src/tools/schema.js", 4096), ("src/tools/schema.ts", 16 * 1024),
                          ("src/bridge/packagedProjection.js", 8192),
                          *((name, 64 * 1024) for name in packager["DASHBOARD_CATALOG_CALLERS"]
                            if name != "src/bridge/packagedProjection.js")):
        installed, archived = SERVICE_ROOT / relative, archived_root / relative
        info, other = installed.lstat(), archived.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and info.st_nlink == 1
                and not info.st_mode & 0o133 and installed.resolve(strict=True) == installed
                and stat.S_ISREG(other.st_mode) and archived.resolve(strict=True) == archived
                and 0 < info.st_size == other.st_size <= cap and installed.read_bytes() == archived.read_bytes(),
                "The installed public tool catalog differs from the exact Debian archive.")
    require(not os.path.lexists(SERVICE_ROOT / packager["PUBLIC_CATALOG_RETIRED"]),
            "The installed Debian still contains the stock public tool compactor.")
    module, asset = ((archived_root / item).read_bytes() for item in selected)
    packager["verify_released_public_catalog_payload"](archived_root, module, asset)
    surface, dashboard_asset = ((archived_root / item).read_bytes() for item in dashboard)
    packager["verify_released_public_catalog_payload"](archived_root, surface, dashboard_asset, dashboard=True)

    # Independently compare compact ordered bytes from the current stock
    # generator and installed ordinary native-TS schema using the bundled Node.
    with tempfile.TemporaryDirectory(prefix="catalog-owner-", dir=home) as tmp:
        root = Path(tmp)
        env = {"HOME": str(root), "TMPDIR": str(root), "LC_ALL": "C.UTF-8"}
        program = ("import {getPublicToolSchemas} from './src/tools/schema.js';"
                   "const tools=getPublicToolSchemas();"
                   "if (tools!==getPublicToolSchemas()) process.exit(1);"
                   "process.stdout.write(JSON.stringify(tools));")
        def ordered_bytes(source):
            values = []
            for cwd in (Path(__file__).resolve().parents[1], SERVICE_ROOT):
                result = subprocess.run([SERVICE_NODE, "--input-type=module", "-e", source], cwd=cwd, env=env,
                       stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=12)
                require(result.returncode == 0 and 2 < len(result.stdout) <= 64 * 1024,
                        "The installed tool catalog or its stock comparison was unavailable.")
                values.append(result.stdout)
            require(values[0] == values[1], "The installed Rust catalog changed stock order or tool metadata.")
            return values[0]

        tools = json.loads(ordered_bytes(program))
        dashboard_tools = ordered_bytes("import {getToolMetadata} from './src/tools/surface.js';"
                                        "process.stdout.write(JSON.stringify(getToolMetadata()));")
        require(isinstance(tools, list) and tools and [row["name"] for row in tools]
                == [row["name"] for row in json.loads(dashboard_tools)],
                "The installed Dashboard and MCP disagree about the active registry.")

        # Negative loader controls use only the private staged bytes, never
        # modify installed paths or claim a second public entry point.
        for relative in (*selected, *dashboard, "src/bridge/packagedProjection.js"):
            target = root / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            with target.open("xb") as output:
                output.write((SERVICE_ROOT / relative).read_bytes())
        (root / "package.json").write_text('{"type":"module"}\n', encoding="utf-8")
        for name in ("src/tools/actionCatalog.js", "src/tools/schemaVersion.js"):
            (root / name).symlink_to(SERVICE_ROOT / name)
        result = subprocess.run([SERVICE_NODE, "--input-type=module", "-e", """
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {loadPublicToolCatalog} from './src/tools/publicToolCatalog.js';
import {getToolMetadata} from './src/tools/surface.js';
for (const [asset, load, message] of [
  ['bin/relai-native/public-tool-catalog/project.wasm', loadPublicToolCatalog, 'Installed public tool catalog unavailable.'],
  ['bin/relai-native/dashboard-tool-catalog/project.wasm', getToolMetadata, 'Installed dashboard tool catalog unavailable.']
]) {
  const expected=fs.readFileSync(asset);
  assert(load().length>0);
  const refuse=()=>assert.throws(load,{message});
  fs.unlinkSync(asset);
  refuse();
  const changed=Buffer.concat([expected,Buffer.from([0,1,0])]);
  assert(WebAssembly.validate(changed));
  fs.writeFileSync(asset,changed,{flag:'wx',mode:0o600});
  refuse();
}
process.stdout.write('withheld-and-changed-refused');
"""], cwd=root, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=8)
        require(result.returncode == 0 and result.stdout == b"withheld-and-changed-refused",
                "The exact installed catalog loader did not refuse withheld and changed owners.")
    return tools, hashlib.sha256(asset).hexdigest(), dashboard_tools, hashlib.sha256(dashboard_asset).hexdigest()


def prove_installed_public_catalog_requests(node_pid, token, expected):
    identity = process_identity(node_pid)
    meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "native-installed-fixture", "version": "1.0.0"},
            "io.modelcontextprotocol/clientCapabilities": {}}

    def request(probe, method, parameters=None):
        payload = {"jsonrpc": "2.0", "id": probe, "method": method,
                   "params": {**(parameters or {}), "_meta": meta}}
        status, body = local_service_request("POST", "/mcp", token=token, payload=payload)
        require(status == 200, "The app-owned service rejected ordinary catalog discovery.")
        if not body.startswith(b"{"):
            frames = [line[5:].strip() for line in body.splitlines() if line.startswith(b"data:")]
            require(len(frames) == 1, "Expected one installed catalog response.")
            body = frames[0]
        message = json.loads(body)
        require(message.get("id") == probe and isinstance(message.get("result"), dict),
                "The app-owned service returned another catalog response.")
        return message["result"]

    listed = request(3101, "tools/list")
    discovery = request(3102, "server/discover")
    capabilities = discovery.get("capabilities", {})
    experimental = capabilities.get("experimental", {}).get("relai", {})
    require(listed.get("tools") == expected and all(name in capabilities for name in ("tools", "resources", "events"))
            and experimental.get("toolCount") == len(expected) and experimental.get("compatibilityMode") == "modern",
            "The app-owned service changed public tool schemas, metadata, or discovery.")
    invalid = request(3103, "tools/call", {"name": "relai_process", "arguments": {
        "action": "read", "workspace": PROJECT_ALIAS, "processId": [False]}})
    content = invalid.get("content", [])
    require(invalid.get("isError") is True and "structuredContent" not in invalid and content
            and "processid" in content[0].get("text", "").lower() and process_identity(node_pid) == identity,
            "The real installed SDK did not retain pre-effect catalog validation.")


def prove_installed_saved_profile(home, env, token, verify):
    # Same shipped desktop, disposable display and saved bearer. Each launch
    # owns its own start identity, bounded supervisor window and complete EOF.
    require_service_port_closed()
    with subprocess.Popen(supervisor_command(), env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=None, cwd=home) as supervisor:
        pidfd, window, close_requested = None, None, False
        try:
            require(select.select([supervisor.stdout], [], [], 5)[0], "The saved-profile verifier did not launch the installed app.")
            start = json.loads(supervisor.stdout.readline(256))
            pid = start["pid"]
            pidfd = os.pidfd_open(pid)
            require(process_identity(pid) == (supervisor.pid, start["start_ticks"])
                    and os.path.samefile(f"/proc/{pid}/exe", BINARY), "The saved-profile verifier observed another desktop.")
            deadline = time.monotonic() + 35
            while time.monotonic() < deadline:
                require(app_is_alive(pidfd), "The installed app exited before the saved-profile proof.")
                windows = managed_windows(env)
                if len(windows) == 1 and windows[0][1] == pid:
                    window = windows[0][0]
                    try:
                        service = prove_owned_http_service(pid, token)
                        break
                    except (RuntimeError, OSError, ValueError):
                        pass
                time.sleep(0.1)
            else:
                raise RuntimeError("The ordinary installed service did not become available for the saved-profile proof.")
            result = verify(service)
            requested_at = request_normal_close(pid, pidfd, env, window)
            close_requested = True
            require(supervisor.wait(timeout=CLOSE_TIMEOUT_S + DRAIN_TIMEOUT_S + 1) == 0,
                    "The installed saved-profile verification did not drain normally.")
            receipt = read_supervisor_receipt(supervisor.stdout)
            require(receipt.get("code") == 0 and receipt.get("rust_bootstraps") == 0
                    and 0 <= receipt["exited_at"] - requested_at <= CLOSE_TIMEOUT_S,
                    "The original saved-profile service did not exit at its requested close.")
            require_service_port_closed()
            return result, receipt
        finally:
            try:
                if window is not None and not close_requested and app_is_alive(pidfd):
                    request_normal_close(pid, pidfd, env, window)
                    supervisor.wait(timeout=CLOSE_TIMEOUT_S + DRAIN_TIMEOUT_S + 1)
            finally:
                terminate(supervisor)
                if pidfd is not None:
                    os.close(pidfd)


OPEN_URI_PROBES = (
    # RPC URI is distinct from the corresponding expected stock helper URI.
    (811, "http", "http://uri-fixture.invalid/specimen?one=1&two=2",
                  "http://uri-fixture.invalid/specimen?one=1&two=2"),
    (812, "https", "https://uri-fixture.invalid/specimen|name#inert",
                   "https://uri-fixture.invalid/specimen%7Cname#inert"),
    (813, "mailto", "mailto:fixture@uri-fixture.invalid",
                    "mailto:fixture@uri-fixture.invalid"),
    (814, "mailto", "mailto:fixture%2Btag@uri-fixture.invalid?subject=Sam's%20note",
                    "mailto:fixture%2Btag@uri-fixture.invalid?subject=Sam%27s%20note"),
)
OPEN_URI_RECEIPT = r"""
import json
from pathlib import Path
import sys
root = Path(__file__).parent
expected = json.loads((root / "expected.json").read_text())
assert len(sys.argv) == 2 and sys.argv[1] in expected
probe = str(expected[sys.argv[1]])
try:
    (root / ("claim-" + probe)).touch(exist_ok=False)
except FileExistsError:
    (root / ("duplicate-" + probe)).touch()
    raise
with (root / ("open-" + probe + ".tmp")).open("x") as out:
    json.dump(sys.argv[1:], out)
(root / ("open-" + probe + ".tmp")).rename(root / ("open-" + probe + ".json"))
"""


def prepare_inert_uri_associations(root, env, open_paths=()):
    require_disposable_ci()
    applications = root / "data" / "applications"
    applications.mkdir(parents=True, mode=0o700)
    cfg = root / "config"
    cfg.mkdir(mode=0o700)
    app_id = "relai-fixture-open-uri.desktop"
    recorder = root / "record.py"
    recorder.write_text(OPEN_URI_RECEIPT)
    if open_paths:
        expected = {str(target): probe for probe, target in open_paths}
        schemes, types, field = (), ("text/plain", "inode/directory"), "%f"
    else:
        expected = {helper_uri: probe for probe, _, _, helper_uri in OPEN_URI_PROBES}
        schemes = tuple(dict.fromkeys(scheme for _, scheme, _, _ in OPEN_URI_PROBES))
        types, field = tuple("x-scheme-handler/" + scheme for scheme in schemes), "%u"
    (root / "expected.json").write_text(json.dumps(expected))
    (applications / app_id).write_text(
        '[Desktop Entry]\nType=Application\nName=Inert URI witness\nDBusActivatable=false\n'
        + f'Exec=/usr/bin/python3 -I "{recorder}" {field}\nMimeType=' + ";".join(types) + ";\nNoDisplay=true\n")
    defaults = "".join(f"{kind}={app_id};\n" for kind in types)
    (applications / "mimeinfo.cache").write_text("[MIME Cache]\n" + defaults)
    (cfg / "mimeapps.list").write_text("[Default Applications]\n" + defaults)
    # This uses a real stock GNOME system-helper route: the two distro
    # dispatchers call GIO's desktop association, not a BROWSER fallback.
    # No real user associations, browser profile or desktop apps are used.
    dispatch_env = {**env, "PATH": "/usr/bin:/bin", "XDG_CURRENT_DESKTOP": "GNOME", "DESKTOP_SESSION": "gnome",
                    "XDG_DATA_HOME": str(applications.parent), "XDG_DATA_DIRS": str(applications.parent),
                    "XDG_CONFIG_HOME": str(cfg), "XDG_CONFIG_DIRS": str(cfg),
                    "REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH": "1"}
    for relative in ("/usr/bin/xdg-open", "/usr/bin/xdg-email", "/usr/bin/gio"):
        info = Path(relative).lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and not info.st_mode & 0o7022
                and info.st_mode & 0o111,
                "The disposable URI proof does not have the declared system association helpers.")
    for helper in ("/usr/bin/xdg-open", "/usr/bin/xdg-email"):
        ownership = subprocess.run(["/usr/bin/dpkg-query", "--search", helper], env={"LC_ALL": "C"},
                                   stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                   timeout=4, check=True)
        require(ownership.stdout == f"xdg-utils: {helper}\n".encode("ascii"),
                "The release runtime URI helper does not belong to its declared package.")
    for mime in types:
        xdg = subprocess.run(["/usr/bin/xdg-mime", "query", "default", mime], env=dispatch_env,
                             stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             timeout=4, check=True)
        require(xdg.stdout == (app_id + "\n").encode("ascii"),
                "The distro association does not select the inert desktop witness.")
    subprocess.run(["/usr/bin/python3", "-I", "-c",
                    "from gi.repository import Gio; import sys; "
                    "assert all(Gio.AppInfo.get_default_for_uri_scheme(s).get_id() == sys.argv[1] for s in sys.argv[2:])",
                    app_id, *schemes], env=dispatch_env, timeout=5, check=True)
    if open_paths:
        subprocess.run(["/usr/bin/python3", "-I", "-c",
                        "from gi.repository import Gio; import sys; "
                        "assert all(Gio.AppInfo.get_default_for_type(t, False).get_id() == sys.argv[1] for t in sys.argv[2:])",
                        app_id, *types], env=dispatch_env, timeout=5, check=True)
    return dispatch_env


APPLICATION_PROBES = (
    (831, None, "org.relai.InertOne", "org.relai.InertOne.desktop"),
    (832, None, "org.relai.InertTwo.desktop", "org.relai.InertTwo.desktop"),
)


def prepare_inert_applications(root, env):
    # Resolve only desktop files in this test's private data directory.
    # The registered application has no DBus activation and no user args.
    require_disposable_ci()
    helper = "/usr/bin/gtk-launch"
    info = Path(helper).lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and not info.st_mode & 0o7022
            and info.st_mode & 0o111, "The system application launcher is not an installed executable.")
    ownership = subprocess.run(["/usr/bin/dpkg-query", "--search", helper], env={"LC_ALL": "C"},
                               stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                               stderr=subprocess.DEVNULL, timeout=4, check=True)
    require(ownership.stdout in (b"libgtk-3-bin: /usr/bin/gtk-launch\n",
                                 b"libgtk-3-bin:amd64: /usr/bin/gtk-launch\n"),
            "The system application launcher does not belong to the release dependency.")
    applications = root / "data" / "applications"
    applications.mkdir(parents=True, mode=0o700)
    cfg = root / "config"
    cfg.mkdir(mode=0o700)
    recorder = root / "record.py"
    recorder.write_text(OPEN_URI_RECEIPT)
    expected = {name: probe for probe, _, _, name in APPLICATION_PROBES}
    (root / "expected.json").write_text(json.dumps(expected))
    for desktop in expected:
        (applications / desktop).write_text(
            '[Desktop Entry]\nType=Application\nName=Inert launcher witness\nDBusActivatable=false\n'
            + f'Exec=/usr/bin/python3 -I "{recorder}" {desktop}\nTerminal=false\nNoDisplay=true\n')
    return {**env, "PATH": "/usr/bin:/bin", "XDG_CURRENT_DESKTOP": "GNOME", "DESKTOP_SESSION": "gnome",
            "XDG_DATA_HOME": str(applications.parent), "XDG_DATA_DIRS": str(applications.parent),
            "XDG_CONFIG_HOME": str(cfg), "XDG_CONFIG_DIRS": str(cfg),
            "REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH": "1"}


def verify_desktop_open_uri_dispatches(observations, frames):
    require(isinstance(frames, list) and len(frames) == len(observations) == len(OPEN_URI_PROBES)
            and all(isinstance(row, list) and len(row) == 4 for row in frames)
            and len({row[0] for row in frames}) == len({row[2] for row in frames}) == len(OPEN_URI_PROBES),
            "The installed URI receipt does not have four unique dispatches.")
    for (probe, _, _, _), (observed_probe, method, pid), frame in zip(OPEN_URI_PROBES, observations, frames):
        require(probe == observed_probe and method == "tools/call" and frame[:2] == [pid, method]
                and frame[3] == "relai_desktop:open_uri",
                "The installed URI receipt does not match the observed authorized request.")


def verify_desktop_open_path_dispatches(observations, frames):
    verify_two_desktop_dispatches("relai_desktop:open_path", (821, 822), observations, frames)


def verify_desktop_application_dispatches(observations, frames):
    verify_two_desktop_dispatches("relai_desktop:launch_application", (831, 832), observations, frames)


def verify_two_desktop_dispatches(binding, probes, observations, frames):
    require(isinstance(frames, list) and len(frames) == len(observations) == 2
            and all(isinstance(row, list) and len(row) == 4 for row in frames)
            and len({row[0] for row in frames}) == len({row[2] for row in frames}) == 2,
            f"The installed {binding} receipt did not have two unique dispatches.")
    for probe, (observed_probe, method, pid), frame in zip(probes, observations, frames):
        require(probe == observed_probe and method == "tools/call" and frame[:2] == [pid, method]
                and frame[3] == binding, f"The installed {binding} receipt did not match its request.")


def prove_installed_desktop_open_uri(home, env, token, owner, archive, lifecycle, work):
    prove_installed_desktop_association(home, env, token, owner, archive, lifecycle, work)


def prove_installed_desktop_open_path(home, env, token, owner, archive, lifecycle, work):
    with isolated_reveal_session(home, env) as dispatch_env:
        prove_installed_desktop_association(home, dispatch_env, token, owner, archive, lifecycle, work, open_path=True)


def prove_installed_desktop_application(home, env, token, owner, archive, lifecycle, work):
    with isolated_reveal_session(home, env) as dispatch_env:
        prove_installed_desktop_association(home, dispatch_env, token, owner, archive, lifecycle, work, application=True)


def prove_installed_desktop_association(home, env, token, owner, archive, lifecycle, work, *,
                                        open_path=False, application=False):
    require_disposable_ci()
    require(RELEASE_INPUT and lifecycle in ("fresh", "upgrade") and isinstance(work, str)
            and re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", work),
            "The URI verification requires a real Read-bound Work and selected release DEB.")
    pin, service_sha = owner
    same_owner_file(CANONICAL_RELEASE_OWNER, pin, service_sha)
    meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "native-installed-fixture", "version": "1.0.0"},
            "io.modelcontextprotocol/clientCapabilities": {}}
    with tempfile.TemporaryDirectory(prefix="uri-associations-", dir=home) as temp:
        root = Path(temp)
        state, project = home / ".rel-ai-mcp", (home / "isolated-project" if lifecycle == "fresh"
                                                 else home.parent / "saved-project")
        path_probes = ()
        action, argument, marker_name = "open_uri", "uri", "OPEN_URI"
        probes, auth_ids = OPEN_URI_PROBES, (815, 816)
        if open_path:
            action, argument, marker_name = "open_path", "path", "OPEN_PATH"
            directory = project / "Open # fixture"
            directory.mkdir(mode=0o700)
            leaf = directory / "plain.txt"
            leaf.write_text("Inert file association fixture.\n")
            alias = directory / "original %.txt"
            alias.symlink_to(leaf.name)
            path_probes = ((821, alias), (822, directory))
            probes = tuple((number, "file" if number == 821 else "directory",
                            target.relative_to(project).as_posix(), str(target)) for number, target in path_probes)
            auth_ids = (823, 824)
        if application:
            action, argument, marker_name = "launch_application", "application", "APPLICATION"
            probes, auth_ids = APPLICATION_PROBES, (833, 834)
            owned_env = prepare_inert_applications(root, env)
        else:
            owned_env = prepare_inert_uri_associations(root, env, path_probes)
        binding = "relai_desktop:" + action

        def verify(node_pid):
            identity = process_identity(node_pid)
            observations = []

            def call(number, item, *, credential=token, bound=False, denied=False, missing_owner=False, kind=None):
                positive = not denied
                arguments = {"action": action, argument: item}
                # For HTTPS exercise actual Work-inferred alias, not explicit
                # workspace + Work; independent http/mail also have authority.
                arguments.update({"work_id": work} if bound else {"independent": True, "workspace": PROJECT_ALIAS})
                payload = {"jsonrpc": "2.0", "id": number, "method": "tools/call", "params": {
                    "name": "relai_desktop", "arguments": arguments, "_meta": meta}}
                observed = {}
                missing_application = application and number == 838
                owner_count = int(positive or missing_application)
                prior = preexisting_action_children(node_pid) if owner_count else ()
                require(process_identity(node_pid) == identity, "The app-owned URI service changed before the call.")
                status, body = request_with_action_observation(
                    lambda: local_service_request("POST", "/mcp", token=credential, payload=payload),
                    lambda: observe_owned_read_child(node_pid, pin, service_sha, observed, prior_children=prior),
                    observed, expected_owners=owner_count)
                require_action_child_witnesses(observed, owner_count, number, status=status, response=body)
                require(process_identity(node_pid) == identity, "The app-owned URI service changed during the call.")
                if number in auth_ids:
                    require(status == 401 and "result" not in json.loads(body),
                            "A missing or wrong bearer reached the installed URI action.")
                    return
                if not body.startswith(b"{"):
                    sse = [line[5:].strip() for line in body.splitlines() if line.startswith(b"data:")]
                    require(len(sse) == 1, "Unexpected ordinary URI response framing.")
                    body = sse[0]
                reply = json.loads(body)
                result = reply.get("result", {})
                value = result.get("structuredContent", {})
                require(status == 200 and reply.get("id") == number, "The URI action returned another request.")
                if not positive:
                    require(result.get("isError") is True and not value.get("ok")
                            and not any(key in value for key in ("platform", argument))
                            and (not missing_application or value.get("errorCode") == "NATIVE_DESKTOP_APPLICATION_FAILED")
                            and (not missing_owner or value.get("errorCode") == "NATIVE_ACTION_UNAVAILABLE"),
                            "A rejected URI action was accepted or divulged an extra receipt.")
                    return
                expected = {"ok": True, "workspace": PROJECT_ALIAS, "action": action, "platform": "linux"}
                if open_path:
                    expected["kind"] = kind
                require(not result.get("isError") and all(value.get(key) == expected_value
                        for key, expected_value in expected.items())
                        and not any(key in value for key in (argument, "work_id", "argv", "inode")),
                        "The installed URI action altered its immediate compact result.")
                observations.append((number, "tools/call", next(iter(observed))[0]))

            with disposable_computer_stop_policy(state, project):
                target = probes[0][2]
                call(auth_ids[0], target, credential=None, denied=True)
                wrong = ("f" if token[0] != "f" else "0") + token[1:]
                call(auth_ids[1], target, credential=wrong, denied=True)
                if application:
                    # Clipboard remains unsupported by the selected Debian
                    # desktop. Observe only public refusals on this test's
                    # private display; do not seed or query its clipboard.
                    clip_error = "Structured desktop operations require the Rel.AI desktop launcher."
                    for action_name in ("clipboard_read", "clipboard_write"):
                        arguments = {"action": action_name, "independent": True, "workspace": PROJECT_ALIAS}
                        if action_name == "clipboard_write":
                            arguments["text"] = "inert fixture sentinel (never written)"
                        for offset, credential in enumerate((None, wrong, token)):
                            number = 8510 + 3 * int(action_name == "clipboard_write") + offset
                            payload = {"jsonrpc": "2.0", "id": number, "method": "tools/call", "params": {
                                "name": "relai_desktop", "arguments": arguments, "_meta": meta}}
                            status, body = local_service_request("POST", "/mcp", token=credential, payload=payload)
                            if credential != token:
                                require(status == 401 and "result" not in json.loads(body),
                                        "Clipboard was reached without the app's credential.")
                                continue
                            frames = [line[5:].strip() for line in body.splitlines() if line.startswith(b"data:")]
                            require(body.startswith(b"{") or len(frames) == 1,
                                    "Unexpected unavailable Clipboard response framing.")
                            reply = json.loads(body if body.startswith(b"{") else frames[0])
                            result = reply.get("result", {})
                            content = result.get("structuredContent", {})
                            require(status == 200 and reply.get("id") == number and result.get("isError") is True
                                    and content.get("ok") is False and content.get("error") == clip_error
                                    and not any(name in content for name in ("text", "textLength", "platform")),
                                    "The installed Debian dispatcher changed its Clipboard refusal.")
                    call(835, "../invalid-app", denied=True)
                    call(836, "--help", denied=True)
                    # Nonexistent app: real Rust owner, real launcher nonzero,
                    # no success receipt and no legacy retry.
                    call(838, "org.relai.NonexistentInertApp", denied=True)
                elif open_path:
                    call(825, "../outside-open-path", denied=True)
                else:
                    call(817, "file:///not-an-authorized-uri", denied=True)
                    call(819, "javascript:void(0)", denied=True)
                if WITHHELD_OBSERVER_ORIGIN is not None:
                    with withheld_deb_owner(node_pid, owner):
                        call(837 if application else 826 if open_path else 818, target, denied=True, missing_owner=True)
                require(not any(tuple(root.glob(pattern)) for pattern in ("open-*", "claim-*", "duplicate-*")),
                        "A refused URI reached its desktop handler.")
                for number, kind, item, helper_value in probes:
                    call(number, item, bound=number in (812, 821, 831), kind=kind)
                    marker = root / f"open-{number}.json"
                    deadline = time.monotonic() + 6
                    while not marker.is_file():
                        require(time.monotonic() < deadline, "The inert selected desktop URI handler did not record the launch.")
                        time.sleep(0.02)
                    require(json.loads(marker.read_text()) == [helper_value],
                            "The installed URI helper changed the stock canonicalized URI.")
                require(len(tuple(root.glob("open-*"))) == len(probes),
                        "Unexpected extra URI desktop receipt.")
            return observations

        observed, receipt = prove_installed_saved_profile(home, owned_env, token, verify)
        frames = receipt.get("read_frames")
        if application:
            verify_desktop_application_dispatches(observed, frames)
        elif open_path:
            verify_desktop_open_path_dispatches(observed, frames)
            alias.unlink()
            leaf.unlink()
            directory.rmdir()
        else:
            verify_desktop_open_uri_dispatches(observed, frames)
        require(len(tuple(root.glob("claim-*"))) == len(probes) and not tuple(root.glob("duplicate-*")),
                "The drained disposable URI handler observed an extra effect.")
    same_owner_file(CANONICAL_RELEASE_OWNER, pin, service_sha)
    verifier = runpy.run_path(str(Path(__file__).with_name("verify-linux-native-deb-upgrade.py")))
    archive_sha = verifier["verify_build_artifact"](archive)
    print(f"RELAI_INSTALLED_DEB_DESKTOP_{marker_name}_DISPATCH=" + json.dumps({
        "lifecycle": lifecycle, "verifiedProbes": [number for number, _, _, _ in probes],
        "productionDispatch": {"entrypoint": "installed-production-default", "method": "tools/call",
            "transport": "streamable-http", "routedBinding": binding, "handler": "rust",
            "implementationCrate": "relai-mcp", "usedLegacyFallback": False,
            "serviceSha256": service_sha, "releaseArtifactSha256": archive_sha}
    }, separators=(",", ":")), flush=True)


# Only a new, private, non-activating test bus is permitted. This keeps
# both file selection endpoints inert even if the host has its own portal.
@contextmanager
def isolated_reveal_session(home, env):
    require_disposable_ci()
    with tempfile.TemporaryDirectory(dir=home, prefix="reveal-bus-") as directory:
        config = Path(directory) / "session.conf"
        config.write_text('<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>'
                          '<auth>EXTERNAL</auth><policy context="default">'
                          '<allow own="*"/><allow send_destination="*"/>'
                          '<allow receive_sender="*"/></policy></busconfig>')
        with subprocess.Popen(["/usr/bin/dbus-daemon", "--nofork", "--nopidfile",
                               "--print-address=1", "--config-file=" + str(config)],
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              env={"HOME": directory, "PATH": "/usr/bin:/bin"}) as daemon:
            try:
                require(select.select([daemon.stdout], [], [], 5)[0], "No private Reveal bus.")
                address = daemon.stdout.readline(256).decode("ascii").strip()
                require(re.fullmatch(r"unix:(?:abstract|path)=/tmp/dbus-[a-zA-Z0-9]+,guid=[0-9a-f]{32}", address)
                        and address != env.get("DBUS_SESSION_BUS_ADDRESS") and daemon.poll() is None,
                        "The Reveal session is not an isolated, inert bus.")
                yield {**env, "DBUS_SESSION_BUS_ADDRESS": address, "REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH": "1"}
            finally:
                terminate(daemon)


REVEAL_RECORDER = r"""
import fcntl, json, os, pathlib, re, sys, time
from gi.repository import Gio, GLib
home = pathlib.Path(sys.argv[1])
portal = sys.argv[2] == "portal"
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
owner = "org.freedesktop.portal.Desktop" if portal else "org.freedesktop.FileManager1"
location = "/org/freedesktop/portal/desktop" if portal else "/org/freedesktop/FileManager1"
node = Gio.DBusNodeInfo.new_for_xml(
    '<node><interface name="org.freedesktop.portal.OpenURI">'
    '<property name="version" type="u" access="read"/><method name="OpenDirectory">'
    '<arg type="s" direction="in"/><arg type="h" direction="in"/><arg type="a{sv}" direction="in"/>'
    '<arg type="o" direction="out"/></method></interface></node>' if portal else
    '<node><interface name="org.freedesktop.FileManager1"><method name="ShowItems">'
    '<arg type="as" direction="in"/><arg type="s" direction="in"/>'
    '</method></interface></node>')
def show(connection, sender, path, interface, method, parameters, invocation):
    pid = connection.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus",
        "org.freedesktop.DBus", "GetConnectionUnixProcessID", GLib.Variant("(s)", (sender,)),
        GLib.VariantType.new("(u)"), Gio.DBusCallFlags.NONE, 600, None).unpack()[0]
    deadline = time.monotonic() + 1.4
    while not (home / ("observe-" + str(pid))).is_file() and time.monotonic() < deadline:
        time.sleep(.01)
    if not (home / ("observe-" + str(pid))).is_file():
        invocation.return_dbus_error("org.freedesktop.FileManager1.Failed", "Unobserved fixture sender")
        return
    args = parameters.unpack()
    if portal:
        parent, handle, options = args
        assert parent == "" and handle == 0 and set(options) == {"handle_token"}
        token = options["handle_token"]
        assert re.fullmatch(r"relai_[0-9a-f]{32}", token)
        request = location + "/request/" + sender[1:].replace(".", "_") + "/" + token
        files = invocation.get_message().get_unix_fd_list()
        assert files.get_length() == 1
        fd = files.get(handle)
        try:
            info = os.fstat(fd)
            assert fcntl.fcntl(fd, fcntl.F_GETFL) & os.O_PATH
            args = [info.st_dev, info.st_ino]
        finally:
            os.close(fd)
    with (home / ("item-" + str(pid))).open("x") as out:
        json.dump([path, interface, method, args], out)
    if portal:
        invocation.return_value(GLib.Variant("(o)", (request,)))
        connection.emit_signal(sender, request, "org.freedesktop.portal.Request", "Response",
                               GLib.Variant("(ua{sv})", (0, {})))
    else:
        invocation.return_value(GLib.Variant("()", ()))
def version(connection, sender, path, interface, name):
    assert portal and name == "version" and interface == "org.freedesktop.portal.OpenURI"
    current = 3 if (home / "enable-v3").is_file() else 2
    (home / ("version-" + str(current))).touch(exist_ok=True)
    return GLib.Variant("u", current)
registration = bus.register_object(location, node.interfaces[0], show, version if portal else None, None)
lease = Gio.bus_own_name_on_connection(bus, owner, Gio.BusNameOwnerFlags.DO_NOT_QUEUE,
    lambda *_: print("ready", flush=True), lambda *_: sys.exit(1))
assert registration and lease
GLib.MainLoop().run()
"""


@contextmanager
def record_reveal(witness, bus_env, endpoint):
    with subprocess.Popen(["/usr/bin/python3", "-I", "-c", REVEAL_RECORDER, str(witness), endpoint],
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          env=bus_env) as recorder:
        try:
            require(select.select([recorder.stdout], [], [], 5)[0] and recorder.stdout.readline(32) == b"ready\n",
                    "Inert Reveal endpoint could not own its disposable bus name.")
            yield
            require(recorder.poll() is None, "The inert Reveal endpoint stopped unexpectedly.")
        finally:
            terminate(recorder)


def prove_deb_desktop_reveal(project, state, node_pid, owner, work, token, bus_env):
    require_disposable_ci()
    pin, binary_sha = owner
    identity = process_identity(node_pid)
    observations = []
    meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "native-installed-fixture", "version": "1.0.0"},
            "io.modelcontextprotocol/clientCapabilities": {}}
    require(isinstance(work, str) and re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", work),
            "Reveal requires the real post-adoption Work returned and bound by ordinary Read.")
    with (disposable_computer_stop_policy(state, project),
          tempfile.TemporaryDirectory(prefix="reveal-", dir=state.parent) as temporary):
        witness = Path(temporary)
        folder = project / "Reveal # folder"
        folder.mkdir(mode=0o700)
        leaf = folder / "exact synthetic.txt"
        leaf.write_bytes(b"FileManager1 selection fixture.\n")
        outside = state.parent / "outside-reveal"
        outside.write_text("Outside configured sources.\n")
        link = folder / "escape.txt"
        link.symlink_to(outside)

        def call(number, path, *, credential=token, work_id=None):
            positive = number in (804, 805)
            expected = int(positive)
            arguments = {"action": "reveal_path", "path": path}
            if work_id is None:
                arguments.update(workspace=PROJECT_ALIAS, independent=True)
            else:
                # Resolve the bound alias from genuine Work, not the request.
                arguments["work_id"] = work_id
            payload = {"jsonrpc": "2.0", "id": number, "method": "tools/call", "params": {
                "name": "relai_desktop", "arguments": arguments, "_meta": meta}}
            require(process_identity(node_pid) == identity, "The separately observed Reveal service changed.")
            observed = {}
            prior = preexisting_action_children(node_pid) if positive else ()

            def observe():
                observe_owned_read_child(node_pid, pin, binary_sha, observed, prior_children=prior)
                if positive and list(observed.values()) == [True]:
                    pid, _ = next(iter(observed))
                    (witness / ("observe-" + str(pid))).touch(exist_ok=True)

            status, response = request_with_action_observation(
                lambda: local_service_request("POST", "/mcp", token=credential, payload=payload),
                observe, observed, expected_owners=expected)
            require_action_child_witnesses(observed, expected, number, status=status, response=response)
            require(process_identity(node_pid) == identity, "The Reveal service changed during its request.")
            if number in (806, 810):
                require(status == 401 and "result" not in json.loads(response),
                        "A missing or wrong bearer reached installed Reveal.")
                return None
            if not response.startswith(b"{"):
                frames = [line[5:].strip() for line in response.splitlines() if line.startswith(b"data:")]
                require(len(frames) == 1, "Unexpected installed Reveal response framing.")
                response = frames[0]
            reply = json.loads(response)
            require(status == 200 and reply.get("id") == number, "The installed Reveal returned another request.")
            if not positive:
                require_withheld_reply(reply, "desktop-reveal", probe_id=number)
                return None
            result = reply.get("result", {})
            require("error" not in reply and isinstance(result, dict) and not result.get("isError"),
                    "The selected installed Reveal request did not complete under normal profile rules.")
            observations.append((number, "tools/call", next(iter(observed))[0]))
            return result

        file_label = leaf.relative_to(project).as_posix()
        try:
            with (record_reveal(witness, bus_env, "file-manager"),
                  record_reveal(witness, bus_env, "portal")):
                call(806, file_label, credential=None)
                wrong = ("f" if token[0] != "f" else "0") + token[1:]
                call(810, file_label, credential=wrong)
                call(807, "../outside-reveal")
                call(809, link.relative_to(project).as_posix())
                if WITHHELD_OBSERVER_ORIGIN is not None:
                    with withheld_deb_owner(node_pid, owner):
                        call(808, file_label)
                require(not tuple(witness.glob("item-*")), "A denied Reveal reached its desktop endpoint.")

                def selected(number, target, kind, work_id, effect):
                    result = call(number, target.relative_to(project).as_posix(), work_id=work_id)
                    body = result["structuredContent"]
                    expected = {"ok": True, "workspace": PROJECT_ALIAS, "action": "reveal_path",
                                "kind": kind, "platform": "linux"}
                    require(all(body.get(key) == value for key, value in expected.items())
                            and not any(key in body for key in ("path", "work_id", "uri", "device", "inode", "root")),
                            "The installed Reveal did not preserve its compact public result.")
                    request_id, _, sender = observations[-1]
                    require(request_id == number and json.loads((witness / ("item-" + str(sender))).read_bytes())
                            == effect, "The native caller did not select the authorized item by the expected route.")

                # Both endpoints are alive. Old portal versions lack OpenDirectory;
                # no item can have reached the portal when ShowItems is selected.
                selected(804, folder, "directory", None, ["/org/freedesktop/FileManager1",
                         "org.freedesktop.FileManager1", "ShowItems", [[folder.as_uri()], ""]])
                require((witness / "version-2").is_file(), "Reveal skipped the obsolete portal preflight.")
                (witness / "enable-v3").touch(exist_ok=False)
                info = leaf.stat()
                selected(805, leaf, "file", work, ["/org/freedesktop/portal/desktop",
                         "org.freedesktop.portal.OpenURI", "OpenDirectory", [info.st_dev, info.st_ino]])
                require((witness / "version-3").is_file(), "Reveal skipped the current portal preflight.")
                require(len(tuple(witness.glob("item-*"))) == 2, "Reveal issued another selection.")
            require(leaf.read_bytes() == b"FileManager1 selection fixture.\n" and link.is_symlink(),
                    "Reveal changed its disposable filesystem fixture.")
        finally:
            link.unlink(missing_ok=True)
            leaf.unlink(missing_ok=True)
            folder.rmdir()
            outside.unlink(missing_ok=True)
    return observations


def verify_desktop_reveal_dispatches(observations, frames):
    binding = "relai_desktop:reveal_path"
    require(isinstance(frames, list) and len(frames) == len(observations) == 2
            and all(isinstance(row, list) and len(row) == 4 for row in frames)
            and len({row[0] for row in frames}) == len({row[2] for row in frames}) == 2,
            "The installed Reveal receipt did not have two unique dispatches.")
    for probe, (observed_probe, method, pid), frame in zip((804, 805), observations, frames):
        require(probe == observed_probe and method == "tools/call" and frame[:2] == [pid, method]
                and frame[3] == binding, "The installed Reveal receipt did not match its authorized request.")


def prove_installed_desktop_reveal(home, env, project, state, token, owner, archive, lifecycle, work):
    require_disposable_ci()
    require(RELEASE_INPUT and lifecycle in ("fresh", "upgrade"), "Invalid installed Reveal verification role.")
    pin, binary_sha = owner
    same_owner_file(CANONICAL_RELEASE_OWNER, pin, binary_sha)
    with isolated_reveal_session(home, env) as dispatch_env:
        observed, receipt = prove_installed_saved_profile(
            home, dispatch_env, token,
            lambda service: prove_deb_desktop_reveal(project, state, service, owner, work, token, dispatch_env))
    verify_desktop_reveal_dispatches(observed, receipt.get("read_frames"))
    same_owner_file(CANONICAL_RELEASE_OWNER, pin, binary_sha)
    verifier = runpy.run_path(str(Path(__file__).with_name("verify-linux-native-deb-upgrade.py")))
    archive_sha = verifier["verify_build_artifact"](archive)
    print("RELAI_INSTALLED_DEB_DESKTOP_REVEAL_DISPATCH=" + json.dumps({
        "lifecycle": lifecycle, "verifiedProbes": [804, 805], "productionDispatch": {
            "entrypoint": "installed-production-default", "method": "tools/call", "transport": "streamable-http",
            "routedBinding": "relai_desktop:reveal_path", "handler": "rust", "implementationCrate": "relai-mcp",
            "usedLegacyFallback": False, "serviceSha256": binary_sha, "releaseArtifactSha256": archive_sha
        }
    }, separators=(",", ":")), flush=True)


def prove_installed_workspace_queue(home, env, project, token, owner, archive_extract, archive, lifecycle):
    require_disposable_ci()
    require(RELEASE_INPUT and lifecycle in ("fresh", "upgrade"), "Invalid installed queue verification role.")
    queue_sha = installed_workspace_queue(archive_extract)
    mutation_health_sha = installed_mutation_health(archive_extract)
    system_git_sha = installed_system_git_version(home, archive_extract)
    bearer_sha = installed_local_bearer(archive_extract)
    prove_installed_bearer_loader(home)
    catalog, catalog_sha, dashboard_tools, dashboard_sha = installed_public_catalog(home, archive_extract)
    # A sequential normal launch of the same profile; leave the original
    # traced supervisor, its fixed receipt bound and every canonical row intact.
    clean_env = {key: value for key, value in env.items() if key not in (
        "REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH", "REL_AI_MCP_GIT")}
    # The ordinary resolver gets its usual fixed Ubuntu Git path; no helper or
    # product selection flag is supplied. Other configured paths remain stock.
    clean_env["PATH"] = "/usr/bin:/bin"

    def verify(service):
        prove_installed_local_bearer_requests(service, token)
        prove_installed_public_catalog_requests(service, token, catalog)
        prove_workspace_queue_calls(service, token, project, owner, home, dashboard_tools)

    with disposable_workspace_queue_alias(home, clean_env, project, lifecycle):
        prove_installed_saved_profile(home, clean_env, token, verify)
    archive_sha = digest(archive)
    print(f"RELAI_INSTALLED_DEB_WORKSPACE_QUEUE={lifecycle} archive={archive_sha} sha256={queue_sha} "
          "owned-bearer cross-alias-wait cancelled-before-effect admitted-drained", flush=True)
    print(f"RELAI_INSTALLED_DEB_MUTATION_HEALTH={lifecycle} archive={archive_sha} sha256={mutation_health_sha} "
          "normal-app authenticated-dashboard authenticated-diagnostics unauthorized-denied owned-live-record-unchanged", flush=True)
    print(f"RELAI_INSTALLED_DEB_SYSTEM_GIT_VERSION={lifecycle} archive={archive_sha} sha256={system_git_sha} "
          "normal-app authenticated-diagnostics fixed-system-git verified-archive no-node-fallback", flush=True)
    print(f"RELAI_INSTALLED_DEB_LOCAL_BEARER={lifecycle} archive={archive_sha} sha256={bearer_sha} "
          "normal-local-cli unauthorized-refused authorized-sdk method-order withheld-loader changed-loader drained", flush=True)
    print(f"RELAI_INSTALLED_DEB_PUBLIC_TOOL_CATALOG={lifecycle} archive={archive_sha} sha256={catalog_sha} "
          f"tools={len(catalog)} ordered-schema metadata discover sdk-validation withheld-loader changed-loader drained", flush=True)
    print(f"RELAI_INSTALLED_DEB_DASHBOARD_TOOL_CATALOG={lifecycle} archive={archive_sha} sha256={dashboard_sha} "
          f"tools={len(catalog)} normal-app authenticated-dashboard ordered-metadata unauthorized-denied "
          "withheld-loader changed-loader drained", flush=True)


def prove_selected_deb_read(node_pid, token, project, owner, state):
    pin, sha256 = owner
    identity = process_identity(node_pid)
    meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "native-installed-fixture", "version": "1.0.0"},
            "io.modelcontextprotocol/clientCapabilities": {}}
    text = "Rust-owned installed fixture\n"
    source = project / "read-proof.txt"
    # Prove the normal streaming effect as well as the small returned slice.
    # A legitimate longer digest observation also leaves time to sample the
    # live short-lived child; no debugger, stop signal or forced scheduling.
    line_nonce = secrets.token_hex(12)
    first_line = f"const label = 'Café 雪 {line_nonce}';\r\n"
    source.write_bytes(b"x" * (17 * 1024 * 1024) + b"\n" + text.encode() + first_line.encode())
    source_sha = digest(source)
    artifact = bytes(range(256)) * 576
    artifact_path = project / "read-proof.bin"
    with artifact_path.open("xb") as fixture:
        fixture.write(artifact)

    # Seed before any Work or Snapshot can warm the index.
    symbol_file = project / "installed-symbol.js"
    symbol_source = b"export function relaiInstalledSymbol() { return 42; }\nrelaiInstalledSymbol();\n"
    with symbol_file.open("xb") as stream:
        stream.write(symbol_source)

    observations = []

    def call(request_id, method, params, *, canonical=False, admitted=True, refusal=None,
             finite_owner=None, pending_exec=None, ui_proof=False, ui_start_timeout=None, ui_start_launch=None,
             browser_start_launch=None):
        if pending_exec is not None:
            # Only the just-pinned pending producer may overlap this call. It
            # cannot stand in for the independently measured Work Stop child.
            require(request_id == 250 and canonical and process_identity(pending_exec[0]) == (node_pid, pending_exec[1]),
                    "Work Stop did not start with its original live producer.")
        payload = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": {**params, "_meta": meta}}
        require(process_identity(node_pid) == identity, "The desktop-owned service changed before the request.")
        observed = {}
        owner_fds = {} if request_id in (26, 73, 180, 220, 260, 270, 274, 290, 310, 370, 380, 390, 410, 420, 430) and canonical else None
        deadline = time.monotonic() + 5 if owner_fds is not None else None
        push_unit = push_uses_worktree_unit(request_id, method, params,
                                            canonical=canonical, admitted=admitted, refusal=refusal)
        commit_unit = commit_uses_worktree_unit(request_id, method, params,
                                                canonical=canonical, admitted=admitted, refusal=refusal)
        # This exec-stdio sibling is not a public Exec or a second Publish
        # coordinator. Give it the same independent proc witness as Checks.
        draft_unit = draft_uses_worktree_unit(request_id, method, params,
                                              canonical=canonical, admitted=admitted, refusal=refusal)
        edit_unit = unified_edit_uses_worktree_unit(request_id, method, params,
                                                    canonical=canonical, admitted=admitted, refusal=refusal)
        worktree_denial = request_id in GIT_WORKTREE_DENIAL_PROBES
        if worktree_denial:
            args = params.get("arguments", {})
            require(admitted and not canonical and refusal is None and method == "tools/call"
                    and ((request_id == 332 and params.get("name") == "relai_publish" and args == {
                        "workspace": PROJECT_ALIAS, "action": "draft_pr", "base": "HEAD~1", "head": "HEAD",
                    }) or (request_id == 482 and params.get("name") == "relai_edit" and args == {
                        "workspace": PROJECT_ALIAS, "work_id": work, "updateText": NONREPO_EDIT_PATCH,
                        "runChecks": False, "returnDiff": False,
                    })), "Only the exact denied Git fixtures may observe a non-worktree owner.")
        diagnostic_units = {} if (worktree_denial or commit_unit or push_unit or draft_unit or edit_unit
                                  or validation_uses_check_unit(params)) else None
        needs_ceiling = request_id in (51, 53)  # real single and batched non-Git regex effects
        budget_seen = False
        credential = token if admitted else None
        observation = {"ui_proof": True} if ui_proof else {}
        if ui_proof and ui_start_timeout is not None:
            observation["ui_start_timeout"] = ui_start_timeout
        if ui_proof and ui_start_launch is not None:
            observation["ui_start_launch"] = ui_start_launch
        if browser_start_launch is not None:
            require(request_id == 644 and admitted and refusal is None and not ui_proof,
                    "Unexpected Browser launch witness request.")
            observation["browser_start_launch"] = browser_start_launch
        if request_id in BROWSER_RESUME_DENIALS:
            kind, _, action = BROWSER_RESUME_DENIALS[request_id]
            require(admitted and not canonical and refusal == kind and method == "tools/call"
                    and params.get("name") == "relai_browser" and params.get("arguments", {}).get("action") == action,
                    "Invalid Browser Resume denial probe.")
        if request_id in (778, 779):
            require(admitted and not canonical and refusal == ("browser-download-task" if request_id == 778 else "browser-download")
                    and method == "tools/call" and params.get("name") == "relai_browser"
                    and params.get("arguments", {}).get("action") == "download",
                    "Invalid denied Browser Download probe.")
        if request_id in BROWSER_HANDOFF_DENIALS:
            kind, _, action = BROWSER_HANDOFF_DENIALS[request_id]
            require(admitted and not canonical and refusal == kind and method == "tools/call"
                    and params.get("name") == "relai_browser" and params.get("arguments", {}).get("action") == action,
                    "Invalid Browser Handoff denial probe.")
        if request_id in (647, 648):
            require(admitted and not canonical
                    and refusal == ("browser-stop-task" if request_id == 647 else "browser-stop")
                    and method == "tools/call" and params.get("name") == "relai_browser"
                    and params.get("arguments", {}).get("action") == "stop",
                    "Invalid denied Browser Stop probe.")
        if request_id in (666, 667):
            require(admitted and not canonical
                    and refusal == ("browser-open-tab-task" if request_id == 666 else "browser-open-tab")
                    and method == "tools/call" and params.get("name") == "relai_browser"
                    and params.get("arguments", {}).get("action") == "open_tab",
                    "Invalid denied Browser Open Tab probe.")
        if request_id in BROWSER_SNAPSHOT_DENIALS:
            require(admitted and not canonical and refusal == BROWSER_SNAPSHOT_DENIALS[request_id][0]
                    and method == "tools/call" and params.get("name") == "relai_browser"
                    and params.get("arguments", {}).get("action") == "snapshot",
                    "Invalid denied Browser Snapshot probe.")
        if request_id in BROWSER_UPLOAD_DENIALS:
            require(admitted and not canonical and refusal == BROWSER_UPLOAD_DENIALS[request_id][0]
                    and method == "tools/call" and params.get("name") == "relai_browser"
                    and params.get("arguments", {}).get("action") == "upload",
                    "Invalid Browser Upload custody probe.")
        if request_id in BROWSER_INTERACT_DENIALS:
            require(admitted and not canonical and refusal == BROWSER_INTERACT_DENIALS[request_id][0]
                    and method == "tools/call" and params.get("name") == "relai_browser"
                    and params.get("arguments", {}).get("action") == "interact",
                    "Invalid Browser Interact denial probe.")
        if request_id in BROWSER_SCREENSHOT_DENIALS:
            kind, _, action = BROWSER_SCREENSHOT_DENIALS[request_id]
            require(admitted and not canonical and refusal == kind and method == "tools/call"
                    and params.get("name") == "relai_browser" and params.get("arguments", {}).get("action") == action,
                    "Invalid Browser Screenshot or wait gate denial.")
        if request_id == 696:
            args = params.get("arguments", {})
            require(admitted and not canonical and refusal == "browser-wait-user"
                    and method == "tools/call" and params.get("name") == "relai_browser"
                    and set(args) == {"workspace", "work_id", "action", "sessionId", "interaction", "state", "target", "timeoutMs"}
                    and args["action"] == "interact" and args["interaction"] == "wait" and args["state"] == "visible"
                    and args["timeoutMs"] == 2500
                    and args["target"] == {"by": "role", "value": "heading", "name": "Inert redirected fixture", "exact": True},
                    "Invalid Browser Interact user-control wait denial.")
        # Authority denials start no child. The admitted non-Git fixture
        # instead witnesses the exact Rust probe before it refuses the cwd.
        if (worktree_denial or canonical or not admitted or refusal in ("browser-close-tab", "browser-open-tab", "browser-open-tab-task") or request_id in BROWSER_HANDOFF_DENIALS
                or request_id in BROWSER_SNAPSHOT_DENIALS or request_id in BROWSER_RESUME_DENIALS
                or request_id in BROWSER_SCREENSHOT_DENIALS or request_id in BROWSER_UPLOAD_DENIALS
                or request_id in BROWSER_INTERACT_DENIALS
                or request_id in (339, 487, 489, 497, 534, 535, 558, 559, 578, 579, 588, 589, 598, 599, 608, 609, 611,
                                  628, 629, 636, 637, 638, 639, 647, 648, 663, 664, 665, 688, 689, 709, 778, 779)):
            expected_owners = (2 if request_id in COORDINATED_PROBES else 1) if canonical or worktree_denial else 0
            # An authorization denial admits no witness. The finite Exec / Stop
            # pair retains its stricter rule: only the exact already-pinned
            # producer may overlap, never an arbitrary pre-existing child.
            # The exact release fixture uses Ubuntu's stock system Git. This
            # applies to Draft, unified Edit, Commit and Push, including
            # denials. Only exact Work status v1 during Commit may launch
            # directly. No raw argv or paths leave the observer, and an
            # unsampled process is not proof.
            fixed_git_probe = request_id if request_id in FIXED_GIT_PROBES else None
            forbidden_git = Path("/usr/bin/git").stat() if fixed_git_probe is not None else None
            unit_count = {330: 4, 331: 5, 480: 3, 481: 11, 490: 8}.get(request_id, 3 if edit_unit else 1)
            prior_children = (preexisting_action_children(node_pid)
                              if (canonical or forbidden_git is not None)
                              and finite_owner is None and pending_exec is None else ())

            # Commit and short Work observations pin each executable live;
            # defer hashing so a first candidate cannot hide a second one.
            # One extra slot retains a duplicate owner for the exact-count check.
            work_probe = (canonical and admitted and refusal is None and method == "tools/call"
                          and params.get("name") == "relai_work"
                          and params.get("arguments", {}).get("action") in ("status", "result"))
            slots = expected_owners + unit_count + 1 if commit_unit else 2 if work_probe else 0
            witness_files = ActionWitnessFiles(slots) if slots else None

            def observe():
                nonlocal budget_seen
                observe_owned_read_child(node_pid, pin, sha256, observed,
                                         exec_owner=params.get("name") == "relai_exec",
                                         diagnostic_units=diagnostic_units, owner_fds=owner_fds,
                                         pending_exec=pending_exec, prior_children=prior_children,
                                         forbidden_direct_git=forbidden_git, fixed_git_probe=fixed_git_probe,
                                         witness_files=witness_files)
                if needs_ceiling and not budget_seen:
                    budget_seen = observed_search_ceiling(node_pid, observed)

            lease = None
            if request_id in (16, 26):
                require_disposable_ci()
                exact_probe = (method == "resources/read" if request_id == 16 else
                               method == "tools/call" and params == tool("relai_exec", {
                                   "work_id": work, "executable": "/usr/bin/cat",
                                   "argv": [artifact_path.name], "maxOutputBytes": 1000,
                               }) and finite_owner is None and pending_exec is None)
                require(canonical and admitted and refusal is None and exact_probe,
                        "Only the exact fixture redemption and retained Exec may hold a file lease.")
                # For #26 cat's real open keeps its Rust controller live.
                # The file, command, response and later private PID/UUID join
                # are the same as in the ordinary retained-output proof.
                lease = (request_id, artifact_path, artifact)
            definition_running = None
            if (request_id == 290 and canonical and admitted and refusal is None and method == "tools/call"
                    and params.get("name") == "relai_inspect" and params.get("arguments", {}).get("action") == "definition"):
                definition_running = (params["arguments"].get("work_id"), deadline)
            try:
                status, response = request_with_action_observation(
                    lambda: local_service_request("POST", "/mcp", token=credential, payload=payload, **observation),
                    observe, observed, expected_owners=expected_owners, diagnostic_units=diagnostic_units,
                    fixture_lease=lease, definition_running=definition_running,
                    unit_count=unit_count)
                if witness_files is not None:
                    witness_files.verify(sha256)
            finally:
                if witness_files is not None:
                    witness_files.close()
            require(not needs_ceiling or budget_seen,
                    f"Missing the installed Search child address-space ceiling for request {request_id}.")
            prior_status_pids = (tuple(pid for probe, _, pid in observations if probe in STATUS_OBSERVATIONS)
                                 if work_probe and request_id in STATUS_OBSERVATIONS
                                 and params["arguments"]["action"] == "status" else None)
            require_action_child_witnesses(observed, expected_owners, request_id,
                                           status=status, response=response, prior_status_pids=prior_status_pids)
            if diagnostic_units is not None:
                require_action_unit_witness(
                    observed, diagnostic_units, canonical or worktree_denial,
                    "A refused Git cwd lacked its separate pinned Rust worktree check." if worktree_denial else
                    "Commit did not have its exact separate pinned command-stream guests." if commit_unit else
                    "Push lacked distinct pinned worktree, remote list, three URL, branch, HEAD and effect guests." if push_unit else
                    "Draft PR did not have its separate pinned worktree, ref and paired diff guests." if draft_unit else
                    "Unified Edit did not have exactly three separate pinned command-stream guests." if edit_unit else
                    "Validation did not have exactly one separate pinned check process.",
                    unit_count=unit_count,
                    commit_probe=(request_id, status, response) if commit_unit else None)
        else:
            status, response = local_service_request("POST", "/mcp", token=credential, payload=payload,
                                                     **observation)
        require(process_identity(node_pid) == identity, "The desktop-owned service changed during the request.")
        if not admitted:
            require(status == 401, "Unauthenticated Read reached the installed service.")
            return None
        if not response.startswith(b"{"):
            frames = [line[5:].strip() for line in response.splitlines() if line.startswith(b"data:")]
            require(len(frames) == 1, "Unexpected MCP response framing in the default installed route.")
            response = frames[0]
        reply = json.loads(response)
        label = params.get("name") if method == "tools/call" else method
        require(status == 200 and reply.get("id") == request_id,
                f"The authenticated installed {label} request failed (HTTP {status}).")
        if request_id in (523, 524, 558, 578, 588, 598, 608, 628, 636, 638):
            expected = "UI_SESSION_TASK_MISMATCH" if request_id != 524 else "UI_SESSION_NOT_FOUND"
            denied = reply.get("result", {})
            body = denied.get("structuredContent", {})
            require(label == "relai_ui" and params["arguments"]["action"] == {558: "viewport", 578: "snapshot", 588: "reload", 598: "screenshot", 608: "navigate", 628: "interact", 636: "console", 638: "network"}.get(request_id, "stop")
                    and not canonical and refusal is None and "error" not in reply
                    and denied.get("isError") is True and body.get("ok") is False and body.get("errorCode") == expected
                    and not any(key in body for key in ("sessionId", "status", "url", "ordinal", "closeFailed", "viewport", "width", "height",
                                                        "title", "snapshot", "truncated", "units", "maxUnits", "suffix", "statusCode", "image"))
                    and (request_id != 628 or not any(key in body for key in ("interaction", "target", "interactionFacts", "input", "key", "selectValue", "timeoutMs")))
                    and (request_id not in (598, 608, 628, 636, 638) or all(part.get("type") == "text" for part in denied.get("content", ())))
                    and (request_id != 638 or (not any(key in body for key in ("networkEntries", "consoleEntries", "count", "cleared", "maxEntries", "clear"))
                                              and not any(label in json.dumps(reply) for label in ("synthetic-network-private", "owned-network.js"))))
                    and (request_id != 636 or (not any(key in body for key in ("consoleEntries", "count", "cleared"))
                                              and "relai-owned-console-" not in json.dumps(reply)))
                    and (request_id != 608 or not any(key in body for key in ("route", "routeFacts", "timeoutMs"))),
                    "The installed UI owner did not refuse a foreign or absent session.")
            return denied
        if worktree_denial:
            require_git_worktree_denial(reply)
            return reply["result"]
        if refusal == "browser-close-tab":
            require(label == "relai_browser" and canonical is False
                    and params.get("arguments", {}).get("action") == "close_tab",
                    "The Browser Close Tab refusal must address a non-dispatching probe.")
            require_browser_close_tab_denial(reply, request_id)
            return reply["result"]
        if refusal == "browser-navigate":
            code = {688: "BROWSER_SESSION_TASK_MISMATCH", 689: "NATIVE_ACTION_UNAVAILABLE"}.get(request_id)
            denied = reply.get("result")
            body = denied.get("structuredContent") if isinstance(denied, dict) else None
            require(label == "relai_browser" and params.get("arguments", {}).get("action") == "navigate"
                    and not canonical and code is not None and "error" not in reply and isinstance(body, dict)
                    and denied.get("isError") is True and body.get("ok") is False and body.get("errorCode") == code
                    and all(isinstance(part, dict) and part.get("type") == "text" for part in denied.get("content", []))
                    and not any(key in body for key in ("sessionId", "tabId", "activeTabId", "url", "title",
                                                        "frames", "statusCode", "profile", "handoff", "ordinal")),
                    "The Browser Navigate denial returned page state or did not fail at the admitted boundary.")
            return denied
        if refusal is not None:
            # Only the scope already in these exact fixture requests may be
            # echoed inside errorDetails. Never infer authority from the reply.
            expected_work_id = (params.get("arguments", {}).get("work_id")
                                if (request_id, refusal) in ((534, "computer-approve-app"), (535, "computer-revoke-app"))
                                else None)
            require_withheld_reply(reply, refusal, probe_id=request_id, expected_work_id=expected_work_id)
            framed = json.dumps(reply)
            require(text.rstrip() not in framed and line_nonce not in framed
                    and base64.b64encode(artifact[:48]).decode("ascii") not in framed,
                    "The withheld failure included fixture bytes outside the expected result.")
            return reply.get("result", {})
        require("error" not in reply, f"The authenticated installed {label} request failed.")
        result = reply.get("result", {})
        if request_id == 354 and label == "relai_work" and canonical:
            require_installed_work_complete_result(result)
        else:
            require(isinstance(result, dict) and not result.get("isError"),
                    f"The selected installed {label} request {request_id} did not complete under normal profile rules.")
        if canonical:
            key = next(iter(observed))
            if owner_fds is not None and result.get("structuredContent", {}).get("status") == "running":
                require(key in owner_fds, "The observed action descriptor was missing.")
                wait_action_release(node_pid, identity, pin, key, owner_fds[key], deadline)
            if finite_owner is not None:
                require(request_id == 252 and label == "relai_exec" and not finite_owner
                        and result.get("structuredContent", {}).get("status") == "running",
                        "Only the unfinished Stop fixture may defer its producer receipt.")
                finite_owner.update(observed)
            else:
                owners = tuple(pid for pid, _ in observed) if request_id in COORDINATED_PROBES else key[0]
                observations.append((request_id, method, owners))
        return result

    def tool(name, arguments):
        return {"name": name, "arguments": {"workspace": PROJECT_ALIAS, **arguments}}

    search_file = project / "installed-search-proof.txt"
    with search_file.open("xb") as stream:
        stream.write(b"InstalledSearchFixture chapter 14\nSecondInstalledNeedle\n")
        # A real, bounded corpus forces a complete scan and stable descriptor digest.
        stream.write(b"ordinary installed fixture padding, not a hit\n" * 48000)
    search_sha = digest(search_file)
    search_args = {"pattern": "InstalledSearchFixture", "glob": search_file.name, "fixed": True, "mode": "compact"}
    call(58, "tools/call", tool("relai_search", search_args), admitted=False)
    history_args = {"action": "history", "kind": "tasks", "limit": 1, "maxResponseBytes": 65536}
    call(88, "tools/call", tool("relai_work", history_args), admitted=False)
    diagnostic_args = {
        "command": "printf '%s\\n' 'src/fixture.ts(7,3): warning TS100: InstalledDiagnosticFixture'",
        "timeoutMs": 11000,
    }
    call(98, "tools/call", tool("relai_validate", diagnostic_args), admitted=False)
    check = "/usr/bin/sleep 0.25 && printf '%s\\n' 'InstalledChecksFixture'"
    checks_args = {"action": "checks", "check": check, "timeoutMs": 11000, "fullOutput": True}
    call(128, "tools/call", tool("relai_validate", checks_args), admitted=False)
    probe_args = {"action": "http", "route": "/health", "timeoutMs": 4000}
    call(158, "tools/call", tool("relai_validate", probe_args), admitted=False)
    read_args = {"paths": [source.name], "startLine": 2, "endLine": 2, "guidanceMode": "none"}
    call(11, "tools/call", tool("relai_read", read_args), admitted=False)
    began = call(12, "tools/call", tool("relai_work", {
        "action": "begin", "mode": "normal", "bootstrap": "none",
        "title": "Installed Read route fixture", "objective": "Read the selected fixture without a fallback.",
        "steps": [{"id": "read", "title": "Read the exact fixture", "status": "in_progress"}],
    }), canonical=True).get("structuredContent", {})
    work = began.get("work_id")
    require(began.get("ok") is True and re.fullmatch(r"[0-9a-f-]{36}", work or ""),
            "The real installed Work route did not create a task.")

    def require_read(value):
        items = value.get("items", [])
        require(value.get("ok") is True and len(items) == 1 and items[0].get("path") == source.name
                and items[0].get("content") == text and items[0].get("sha256") == source_sha,
                "The canonical child did not return the exact requested bytes and descriptor digest.")

    direct = call(13, "tools/call", tool("relai_read", {**read_args, "work_id": work}), canonical=True)
    require_read(direct.get("structuredContent", {}))
    # Keep both denials distinct from #26's 1000-byte signature: reading
    # its queued Result does not acknowledge delivery of the original Exec.
    # Bound this single command below the HTTP synchronous limit so #24
    # must return the terminal owner refusal, not a background admission.
    exec_params = tool("relai_exec", {
        "work_id": work, "executable": "/usr/bin/cat", "argv": ["read-proof.bin"], "maxOutputBytes": 1001,
        "timeoutMs": 4000,
    })
    call(25, "tools/call", exec_params, admitted=False)
    output_ref, pending_operation = prove_retained_deb_read(call, tool, work, artifact)
    operation = deb_result_operation(call, tool, work, output_ref, 100, pending_operation=pending_operation)
    pending_exec = pending_operation is not None
    result_args = tool("relai_work", {"action": "result", "operationId": operation, "work_id": work,
                                    "waitMs": 0, "maxResponseBytes": 65536})
    call(108, "tools/call", result_args, admitted=False)
    print("RELAI_INSTALLED_DEB_RETAINED_READ=work-scoped installed-exec exact-byte-cursor canonical-child", flush=True)
    compose = call(14, "tools/call", tool("relai_compose", {"work_id": work, "code":
        "const read = await tools.relai_read(" + json.dumps(read_args) + "); text(read);"}),
        canonical=True).get("structuredContent", {})
    calls, outputs = compose.get("calls", []), compose.get("outputs", [])
    require(compose.get("ok") is True and len(calls) == len(outputs) == 1
            and calls[0].get("tool") == "relai_read" and calls[0].get("ok") is True,
            "The normal installed Compose route did not complete its one nested Read.")
    require_read(json.loads(outputs[0]["text"]))

    # The public SDK schema hides independent. Omitting work_id selects
    # workspace scope; reuse the exact same arguments for the owner-loss check.
    artifact_params = tool("relai_read", {"asResource": True, "paths": ["read-proof.bin"]})
    issued = call(15, "tools/call", artifact_params, canonical=True)
    links = [item for item in issued.get("content", []) if item.get("type") == "resource_link"]
    issue = issued.get("structuredContent", {})
    items = issue.get("items", [])
    require(len(links) == len(items) == 1
            and re.fullmatch(r"relai://artifact/[A-Za-z0-9_-]{40,4096}", links[0].get("uri", ""))
            and links[0] == issue.get("resourceLink") and items[0].get("resourceUri") == links[0]["uri"]
            and items[0].get("bytes") == len(artifact) and items[0].get("sha256") == hashlib.sha256(artifact).hexdigest(),
            "The installed canonical Read did not issue its exact private resource.")
    uri = links[0]["uri"]
    redeemed = call(16, "resources/read", {"uri": uri}, canonical=True).get("contents", [])
    require(len(redeemed) == 1 and redeemed[0].get("uri") == uri
            and redeemed[0].get("mimeType") == "application/octet-stream"
            and base64.b64decode(redeemed[0].get("blob", ""), validate=True) == artifact,
            "The installed canonical resource route did not return the exact artifact bytes.")
    key = hashlib.sha256(os.fsencode(project.resolve(strict=True))).hexdigest()[:32]
    bucket = state / "review-checkpoints" / key
    review = issue_deb_review(call, tool, project, work, bucket, node_pid, owner)
    immutable = review_inventory(bucket)
    projectless_goal = stopped_deb_goal(call, "goal")
    call(118, "tools/call", projectless_goal[0], admitted=False)
    resume = {"name": "relai_work", "arguments": {**projectless_goal[0]["arguments"], "action": "goal_resume"}}
    call(288, "tools/call", resume, admitted=False)
    denied_goal_update = {"name": "relai_work", "arguments": {
        "work_id": projectless_goal[0]["arguments"]["work_id"], "action": "goal_update", "objective": "Forbidden change",
    }}
    call(308, "tools/call", denied_goal_update, admitted=False)
    # The shared initial generation must contain the inert definition as
    # well as the recipe-free Makefile. Never rely on a delayed watch event.
    inspect_args = {"action": "diagnostics", "maxFiles": 100}
    symbol_args = {"action": "symbol", "symbol": "relaiInstalledSymbol", "maxFiles": 100, "maxResults": 8}
    denied_symbol = tool("relai_inspect", {**symbol_args, "refresh": True})
    call(228, "tools/call", denied_symbol, admitted=False)
    trace_args = {**symbol_args, "action": "trace", "maxDepth": 2}
    denied_trace = tool("relai_inspect", {**trace_args, "refresh": True})
    call(378, "tools/call", denied_trace, admitted=False)
    hover_args = {"action": "hover", "path": symbol_file.name, "line": 2, "column": 3}
    denied_hover = tool("relai_inspect", {**hover_args, "refresh": True})
    call(268, "tools/call", denied_hover, admitted=False)
    references_symbol = {**symbol_args, "action": "references", "path": "Makefile", "line": 1, "column": 1}
    references_location = {**hover_args, "action": "references", "maxResults": 1}
    denied_references = tool("relai_inspect", {**references_location, "refresh": True})
    call(278, "tools/call", denied_references, admitted=False)
    definition_args = {**symbol_args, "action": "definition", "path": symbol_file.name, "line": 2, "column": 3}
    denied_definition = tool("relai_inspect", {**definition_args, "refresh": True})
    call(298, "tools/call", denied_definition, admitted=False)
    implementation_args = {**definition_args, "action": "implementation"}
    denied_implementation = tool("relai_inspect", {**implementation_args, "refresh": True})
    call(318, "tools/call", denied_implementation, admitted=False)
    impact_args = {**symbol_args, "action": "impact", "paths": [symbol_file.name], "maxDepth": 2}
    denied_impact = tool("relai_inspect", {**impact_args, "refresh": True})
    call(388, "tools/call", denied_impact, admitted=False)
    related_args = {"action": "related", "query": symbol_args["symbol"].lower(), "maxFiles": 100, "maxResults": 1}
    denied_related = tool("relai_inspect", {**related_args, "refresh": True})
    call(398, "tools/call", denied_related, admitted=False)
    architecture_args = {"action": "architecture", "refresh": True, "maxFiles": 100, "maxResults": 100}
    denied_architecture = tool("relai_inspect", {**architecture_args, "maxResults": 99})
    audit_args = {**architecture_args, "action": "audit", "refresh": False}
    denied_audit = tool("relai_inspect", {**audit_args, "maxResults": 98})
    call(418, "tools/call", denied_audit, admitted=False)
    call(428, "tools/call", denied_architecture, admitted=False)
    semantic_args = {**related_args, "action": "semantic", "maxBytes": 12000}
    denied_semantic = tool("relai_search", {**semantic_args, "maxResults": 2})
    call(438, "tools/call", denied_semantic, admitted=False)
    # The withheld request must not reuse any previously completed signature.
    denied_inspect = tool("relai_inspect", {**inspect_args, "refresh": True})
    denied_browser = tool("relai_browser", {"action": "status", "work_id": work})
    call(348, "tools/call", denied_browser, admitted=False)
    denied_computer = tool("relai_computer", {"action": "status", "work_id": work})
    call(208, "tools/call", denied_computer, admitted=False)
    call(188, "tools/call", denied_inspect, admitted=False)
    denied_context = tool("relai_work", {"action": "context", "work_id": work, "bootstrap": "full"})
    call(218, "tools/call", denied_context, admitted=False)
    denied_stop = tool("relai_work", {"action": "stop", "work_id": work})
    call(258, "tools/call", denied_stop, admitted=False)
    denied_cancel = tool("relai_work", {"action": "cancel", "work_id": work, "reason": "Denied Cancel fixture"})
    call(328, "tools/call", denied_cancel, admitted=False)
    # Both the replacement and identical retry run on the same original Work.
    # Its already scheduled Status pair checks durable state across owner loss.
    plan_step = {"id": "read", "title": "Read the exact fixture", "status": "in_progress",
                 "detail": "Verified installed plan"}
    plan_target = tool("relai_work", {"action": "plan", "work_id": work, "steps": [plan_step]})
    denied_plan = tool("relai_work", {"action": "plan", "work_id": work,
                                      "steps": [{**plan_step, "detail": "Withheld replacement"}]})
    call(178, "tools/call", denied_plan, admitted=False)
    expected_plan = {"revision": 2, "steps": [plan_step]}
    for number, message in ((170, "Task plan updated with 1 step."), (171, "Task plan is unchanged.")):
        update = call(number, "tools/call", plan_target, canonical=True).get("structuredContent", {})
        require(update.get("ok") is True and update.get("work_id") == work
                and update.get("workspace") == PROJECT_ALIAS and update.get("plan") == expected_plan
                and update.get("message") == message, "The installed Work Plan transition was not exact.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        # A same-app negative, not a productionDispatch or zero-process receipt.
        status_args = tool("relai_work", {"action": "status", "work_id": work, "detail": "compact"})
        before = compact_work_proof(call(17, "tools/call", status_args, canonical=True), work)
        require(before[2] == expected_plan, "Installed Work Plan did not publish its exact revision.")
        with withheld_deb_owner(node_pid, owner):
            call(18, "tools/call", tool("relai_read", {**read_args, "work_id": work}), refusal="read")
            # Same inert Read, distinct Compose signature from #14: an exact
            # retry can legitimately replay that Work's undelivered result.
            call(19, "tools/call", tool("relai_compose", {"work_id": work, "code":
                "const fresh = await tools.relai_read(" + json.dumps(read_args) + "); text(fresh);"}), refusal="compose")
            call(20, "tools/call", artifact_params, refusal="read")
            call(21, "resources/read", {"uri": uri}, refusal="resource")
            call(24, "tools/call", exec_params, refusal="exec")
            call(42, "tools/call", tool("relai_snapshot", {"work_id": work, "includeFiles": True}),
                 refusal="snapshot")
            call(59, "tools/call", tool("relai_search", search_args), refusal="search")
            call(62, "tools/call", tool("relai_changes", {
                "action": "replay", "checkpointId": review[0]["checkpointId"],
            }), refusal="replay")
            call(139, "tools/call", tool("relai_changes", {"path": review[1].name}), refusal="diff")
            saved_tidy = tidy_inventory(state)
            call(169, "tools/call", {"name": "relai_changes", "arguments": {"work_id": work, "maxCandidates": 1.9}},
                 refusal="tidy-plan")
            require(tidy_inventory(state) == saved_tidy, "Withheld Tidy Plan changed its shelf or journal.")
            call(67, "tools/call", tool("relai_changes", {
                "action": "checkpoint", "path": review[1].name, "scope": "workspace",
            }), refusal="checkpoint")
            require(review_inventory(bucket) == immutable, "Withheld Checkpoint changed the saved review shelf.")
            call(72, "tools/call", tool("relai_process", {"action": "list"}), refusal="process-list")
            call(89, "tools/call", tool("relai_work", history_args), refusal="history")
            call(99, "tools/call", tool("relai_validate", diagnostic_args), refusal="diagnostics")
            call(129, "tools/call", tool("relai_validate", checks_args), refusal="checks")
            call(159, "tools/call", tool("relai_validate", probe_args), refusal="http")
            call(349, "tools/call", denied_browser, refusal="browser-status")
            call(209, "tools/call", denied_computer, refusal="computer-status")
            call(189, "tools/call", denied_inspect, refusal="inspect")
            call(219, "tools/call", denied_context, refusal="context")
            call(229, "tools/call", denied_symbol, refusal="inspect-symbol")
            call(379, "tools/call", denied_trace, refusal="inspect-trace")
            call(269, "tools/call", denied_hover, refusal="inspect-hover")
            call(279, "tools/call", denied_references, refusal="inspect-references")
            call(299, "tools/call", denied_definition, refusal="inspect-definition")
            call(259, "tools/call", denied_stop, refusal="work-stop")
            call(319, "tools/call", denied_implementation, refusal="inspect-implementation")
            call(419, "tools/call", denied_audit, refusal="inspect-audit")
            call(439, "tools/call", denied_semantic, refusal="search-semantic")
            call(429, "tools/call", denied_architecture, refusal="inspect-architecture")
            call(329, "tools/call", denied_cancel, refusal="work-cancel")
            call(389, "tools/call", denied_impact, refusal="inspect-impact")
            call(399, "tools/call", denied_related, refusal="inspect-related")
            call(109, "tools/call", result_args, refusal="result")
            call(119, "tools/call", projectless_goal[0], refusal="goal-status")
            call(289, "tools/call", resume, refusal="goal-resume")
            call(309, "tools/call", denied_goal_update, refusal="goal-update")
            require(digest(search_file) == search_sha, "Withheld canonical owner changed the Search fixture.")
            prove_local_service_access(token)
            call(179, "tools/call", denied_plan, refusal="plan")
            call(22, "tools/call", status_args, refusal="status")
        after = compact_work_proof(call(140, "tools/call", status_args, canonical=True), work)
        require(before == after, "Canonical withholding changed the Work's stable scope or plan.")
        print("RELAI_INSTALLED_DEB_STATUS_OWNER_LOSS=same-app authenticated denied restored", flush=True)
        print("RELAI_INSTALLED_DEB_PLAN_OWNER_LOSS=same-app authenticated denied unchanged-plan", flush=True)
        restored = call(23, "tools/call", tool("relai_read", {**read_args, "work_id": work}), canonical=True)
        require_read(restored.get("structuredContent", {}))
        require(digest(source) == source_sha and (project / "read-proof.bin").read_bytes() == artifact,
                "The withheld Read proof changed its input files.")
        print("RELAI_INSTALLED_DEB_EXEC_OWNER_LOSS=same-app authenticated exec-denied non-retryable", flush=True)
        print("RELAI_INSTALLED_DEB_TIDY_PLAN_OWNER_LOSS=same-app authenticated implicit-denied unchanged-shelf-journal",
              flush=True)
        print("RELAI_INSTALLED_DEB_DIFF_OWNER_LOSS=same-app authenticated implicit-denied", flush=True)
        print("RELAI_INSTALLED_DEB_CHECKPOINT_OWNER_LOSS=same-app authenticated denied unchanged-shelf", flush=True)
        print("RELAI_INSTALLED_DEB_OWNER_LOSS=same-app authenticated read compose artifact-denied restored "
              "evidence=response-behavior-only", flush=True)
    # A new post-adoption Work, deliberately not one recovered from stock.
    # Begin and status must omit workspace; only the first public Read supplies it.
    step = {"id": "read", "title": "Bind and read the project", "status": "pending"}
    progress = {"id": "read", "status": "completed", "detail": "Read the installed project."}
    started = call(30, "tools/call", {"name": "relai_work", "arguments": {
        "action": "begin", "mode": "normal", "bootstrap": "none", "title": "Installed first-bind fixture",
        "objective": "Bind the saved project on its first public Read.", "steps": [step],
    }}, canonical=True)["structuredContent"]
    fresh = started.get("work_id")
    require(started.get("ok") is True and re.fullmatch(r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}", fresh or "")
            and fresh != work and "workspace" not in started and started.get("status") == "planning",
            "First-bind proof did not start a new projectless Work.")
    status_args = {"name": "relai_work", "arguments": {"action": "status", "work_id": fresh,
                   "detail": "compact", "maxResponseBytes": 262144}}
    _, before_status, before_plan = compact_work_proof(call(31, "tools/call", status_args, canonical=True), fresh, expected_workspace=None)
    require(before_status == started["status"] and before_plan["steps"] == [step],
            "New projectless Work did not preserve its initial status and plan.")
    first = call(32, "tools/call", tool("relai_read", {
        **read_args, "startLine": 3, "endLine": 3, "maxBytes": 1000, "work_id": fresh, "taskProgress": progress,
    }), canonical=True)["structuredContent"]
    first_window = first_work_read_window(first, source, source_sha, first_line)
    _, after_status, after_plan = compact_work_proof(call(33, "tools/call", status_args, canonical=True), fresh)
    require(after_status == before_status
            and after_plan == {**before_plan, "revision": before_plan["revision"] + 1,
                               "steps": [{**step, **progress}]},
            "The first Read did not persist exactly one authorized binding and inline plan update.")
    first_window = (*first_window, after_plan["revision"] - before_plan["revision"])
    print("RELAI_INSTALLED_DEB_FIRST_WORK_READ=new-projectless-work explicit-workspace persisted-plan", flush=True)
    # The same desktop-owned, authenticated transport must invoke the
    # packaged Snapshot owner, independently and from the bound Work.
    for number, scope in ((40, {"workspace": PROJECT_ALIAS}), (41, {"work_id": fresh})):
        body = call(number, "tools/call", {"name": "relai_snapshot", "arguments": {
            **scope, "includeFiles": True,
        }}, canonical=True)["structuredContent"]
        paths = body.get("files")
        require(body.get("ok") is True and body.get("workspace") == PROJECT_ALIAS
                and isinstance(paths, list) and source.name in paths and "read-proof.bin" not in paths
                and type(body.get("returnedFileCount")) is int and body["returnedFileCount"] == len(paths)
                and type(body.get("skippedCount")) is int and body["skippedCount"] >= 1
                and not any(key in body for key in ("root", "manifestContents", "operationJournal",
                                                   "skipped", "writeGuidance", "snapshotBootstrap", "snapshotProgress")),
                "The installed Snapshot did not honor project scope or connector privacy.")
    require(compact_work_proof(call(43, "tools/call", status_args, canonical=True), fresh) == (fresh, after_status, after_plan),
            "The installed Snapshot changed the Work's stable scope or plan.")
    prove_selected_deb_search(call, tool, fresh, search_file, search_sha, search_args)
    prove_selected_deb_replay(call, tool, fresh, review)
    require(review_inventory(bucket) == immutable, "Installed Replay modified the Checkpoint records.")
    require(compact_work_proof(call(65, "tools/call", status_args, canonical=True), fresh) == (fresh, after_status, after_plan),
            "The installed Replay changed the Work's stable scope or plan.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_REPLAY_OWNER_LOSS=same-app authenticated denied restored", flush=True)
        print("RELAI_INSTALLED_DEB_SEARCH_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for number, scope in ((70, {"workspace": PROJECT_ALIAS}), (71, {"work_id": fresh})):
        body = call(number, "tools/call", {"name": "relai_process", "arguments": {
            **scope, "action": "list", "includeTerminal": True, "limit": 2
        }}, canonical=True)["structuredContent"]
        require(body.get("ok") is True and type(body.get("count")) is int and body["count"] == 0
                and body.get("processes", []) == []
                and not any(key in body for key in ("rows", "principal", "revision", "observedMs")),
                "Process List did not preserve empty, authorized manager scope.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_PROCESS_LIST_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    pending_start = prove_selected_deb_process_read(call, tool, work, node_pid, owner, state)
    # Reuse both real Work issuers and the existing observer, never a direct
    # database seed, manufactured cursor, or inferred process identity.
    first = call(80, "tools/call", tool("relai_work", history_args), canonical=True)["structuredContent"]
    require(first.get("ok") is True and first.get("kind") == "tasks" and first.get("workspace") == PROJECT_ALIAS
            and first.get("hasMore") is True and len(first.get("tasks", [])) == 1
            and first.get("cursor") and first["cursor"] == first["tasks"][0].get("cursor"),
            "The installed Work history first page did not preserve its cursor.")
    second = call(81, "tools/call", tool("relai_work", {**history_args, "cursor": first["cursor"]}),
                  canonical=True)["structuredContent"]
    require(second.get("ok") is True and len(second.get("tasks", [])) == 1
            and {first["tasks"][0].get("work_id"), second["tasks"][0].get("work_id")} == {work, fresh},
            "The installed Work history cursor repeated or omitted a live issuer.")
    activity = call(82, "tools/call", tool("relai_work", {
        "action": "history", "kind": "activity", "taskId": work, "limit": 100, "maxResponseBytes": 65536,
    }), canonical=True)["structuredContent"]
    require(activity.get("ok") is True and activity.get("kind") == "activity"
            and all(item.get("work_id") == work and item.get("workspace") == PROJECT_ALIAS
                    for item in activity.get("entries", []))
            and any(item.get("tool") == "work.begin" and item.get("status") == "succeeded"
                    for item in activity.get("entries", []))
            and not any(key in body for key in ("principalFingerprint", "historyRevision", "dispatchReceipt")
                        for body in (first, second, activity)), "The installed history leaked scope or lost the issuer.")
    require(compact_work_proof(call(83, "tools/call", status_args, canonical=True), fresh) == (fresh, after_status, after_plan),
            "The installed Work history altered the admitted plan or Work.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_HISTORY_OWNER_LOSS=same-app authenticated denied restored", flush=True)
        print("RELAI_INSTALLED_DEB_DIAGNOSTICS_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for number, scope in ((90, {"workspace": PROJECT_ALIAS, "action": "diagnostics"}), (91, {"work_id": fresh})):
        body = call(number, "tools/call", {"name": "relai_validate", "arguments": {
            **scope, **diagnostic_args,
        }}, canonical=True)["structuredContent"]
        require(body.get("ok") is True and body.get("workspace") == PROJECT_ALIAS
                and body.get("commands") == [diagnostic_args["command"]]
                and body.get("diagnosticCount") == body.get("completedUnits") == body.get("totalUnits") == 1
                and body.get("timedOut") is False and body.get("cancelled") is False
                and body.get("truncated") is False and body.get("diagnostics") == [{
                    "path": "src/fixture.ts", "line": 7, "column": 3, "severity": "warning", "code": "TS100",
                    "message": "InstalledDiagnosticFixture", "source": "command",
                }], "The installed Diagnostics action did not interpret its authorized check.")
    require(compact_work_proof(call(92, "tools/call", status_args, canonical=True), fresh) == (fresh, after_status, after_plan),
            "Diagnostics changed the bound Work scope or plan.")
    prove_selected_deb_result(call, tool, work, output_ref, operation, len(artifact), pending_exec=pending_exec)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_RESULT_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    prove_selected_deb_goal_status(call, projectless_goal)
    for number, scope in ((120, {"workspace": PROJECT_ALIAS}), (121, {"work_id": fresh})):
        body = call(number, "tools/call", {"name": "relai_validate", "arguments": {
            **scope, **checks_args,
        }}, canonical=True)["structuredContent"]
        require(body.get("ok") is True and body.get("workspace") == PROJECT_ALIAS
                and body.get("validationStatus") == "passed" and body.get("checks") == [check]
                and body.get("completedUnits") == body.get("executedUnits") == body.get("totalUnits") == 1
                and len(body.get("results", [])) == 1 and body["results"][0].get("exitCode") == 0
                and body["results"][0].get("stdout", "").strip() == "InstalledChecksFixture",
                "Installed Checks did not complete the authorized check.")
    require(compact_work_proof(call(122, "tools/call", status_args, canonical=True), fresh) == (fresh, after_status, after_plan),
            "Checks changed the bound Work scope or plan.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_CHECKS_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_GOAL_STATUS_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    prove_selected_deb_status(call, tool, work, output_ref, operation)
    # This is the disposable application's own existing unauthenticated
    # health endpoint, not an arbitrary listener or a caller-chosen origin.
    for number, scope in ((150, {"workspace": PROJECT_ALIAS}), (151, {"work_id": fresh})):
        body = call(number, "tools/call", {"name": "relai_validate", "arguments": {
            **scope, **probe_args, "timeoutMs": 4000 + number,
        }}, canonical=True)["structuredContent"]
        require(body.get("ok") is True and body.get("workspace") == PROJECT_ALIAS
                # Compact HTTP omits successful argument echoes. The exact URL still binds /health.
                and "route" not in body and "work_id" not in body and body.get("reachable") is True
                and body.get("statusCode") == 200 and body.get("title") == ""
                and body.get("finalUrl") == f"http://{LOOPBACK}:{SERVICE_PORT}/health"
                and type(body.get("responseBytes")) is int and body["responseBytes"] > 0,
                "The configured local health observation was unavailable.")
    require(compact_work_proof(call(152, "tools/call", status_args, canonical=True), fresh) == (fresh, after_status, after_plan),
            "Configured HTTP validation changed the bound Work scope or plan.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_VALIDATE_HTTP_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    makefile = project / "Makefile"
    targets = b"Doctor:\nbuild:\nlint:\n"
    with makefile.open("xb") as stream:
        stream.write(targets)
    witnessed_inspects = set()

    prior_search = set()

    def inspect_bodies(number, arguments, *, name="relai_inspect"):
        require((name, arguments.get("action")) == ("relai_search", "semantic") if number == 430
                else name == "relai_inspect", "The indexed observation used the wrong public route.")
        # A single producer may finish during grace or return its running handle.
        # Status and Result always witness the same operation, never a replay.
        observed = call(number, "tools/call", {"name": name, "arguments": {
            **arguments, "work_id": fresh,
        }}, canonical=True)["structuredContent"]
        inventory = call(number + 1, "tools/call", tool("relai_work", {
            **status_args["arguments"], "operationLimit": 50,
        }), canonical=True)
        require(compact_work_proof(inventory, fresh) == (fresh, after_status, after_plan),
                "Inspect changed the bound Work scope or plan.")
        page = inventory["structuredContent"]
        # Search:text may already have operated on this Work. The final
        # Architecture status is the inventory immediately before Semantic.
        if number == 420:
            prior_search.update(row.get("operationId") for row in page.get("backgroundOperations", [])
                                if row.get("tool") == "relai_search")
        witnessed = prior_search if number == 430 else witnessed_inspects
        rows = [row for row in page.get("backgroundOperations", []) if row.get("tool") == name]
        prior = {row.get("operationId") for row in rows if row.get("operationId") in witnessed}
        require(not page.get("operationsHasMore") and prior == witnessed and len(rows) == len(prior) + 1,
                "The fresh Work lost or duplicated an Inspect operation.")
        rows = [row for row in rows if row.get("operationId") not in prior]
        require(len(rows) == 1 and rows[0].get("work_id") == fresh
                and rows[0].get("workspace") == PROJECT_ALIAS and "result" not in rows[0]
                and re.fullmatch(r"fallback_[A-Za-z0-9_-]{20,160}", rows[0].get("operationId", "")),
                "Inspect did not have exactly one new receipt in the fresh Work.")
        operation_id = rows[0]["operationId"]
        witnessed.add(operation_id)
        retained = call(number + 2, "tools/call", tool("relai_work", {
            "action": "result", "operationId": operation_id, "work_id": fresh, "waitMs": 5000, "maxResponseBytes": 524288,
        }), canonical=True)["structuredContent"]
        row = retained.get("backgroundOperation", {})
        require(retained.get("ok") is True and row.get("tool") == name and row.get("operationId") == operation_id
                and row.get("work_id") == fresh and row.get("workspace") == PROJECT_ALIAS
                and row.get("status") == "completed" and row.get("resultAvailable") is True
                and row.get("resultSource") in ("live", "retained"), "Inspect did not return its own completed receipt.")
        bodies = [row.get("result", {})]
        if observed.get("status") == "running":
            require(observed.get("ok") is True and observed.get("operationId") == operation_id,
                    "Inspect's running handle did not match the completed operation.")
        else:
            bodies.append(observed)
        return bodies

    for body in inspect_bodies(180, inspect_args):
        generation = body.get("index", {}).get("generation")
        require(body.get("ok") is True and body.get("action") == "diagnostics" and body.get("workspace") == PROJECT_ALIAS
                and type(generation) is int and generation > 0 and body.get("diagnosticsExecuted") is False
                and body.get("diagnosticCommands") == [{"key": "make:Doctor", "command": "make Doctor"},
                                                       {"key": "make:lint", "command": "make lint"}]
                and "facts" not in body and "diagnostics" not in body,
                "Inspect did not preserve ordered, non-executing readiness.")
    require(makefile.read_bytes() == targets, "The inspected Makefile changed.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_DIAGNOSTICS_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    prove_selected_deb_goal_pause(call, node_pid, owner)
    # Disabled, metadata-only status in the existing disposable desktop. No
    # input, screenshot, app approval, or change to the Computer setting.
    for number, scope in ((200, {"workspace": PROJECT_ALIAS}), (201, {"work_id": fresh})):
        result = call(number, "tools/call", {"name": "relai_computer", "arguments": {
            "action": "status", **scope,
        }}, canonical=True)
        body = result.get("structuredContent", {})
        require(body.get("ok") is True and body.get("action") == "status" and body.get("workspace") == PROJECT_ALIAS
                and body.get("enabled") is False and body.get("platform") == "linux"
                and body.get("engine") == "@midscene/computer" and type(body.get("available")) is bool
                and body.get("controlling") is False and body.get("approvedApps", []) == []
                and not any(key in body for key in ("lockedBy", "lockSince", "banner", "image", "executed", "observationId"))
                and ("displays" not in body or (type(body["displays"]) is int and body["displays"] >= 0))
                and (("displays" in body and body["available"]) or (not body["available"]
                     and body.get("message", "").startswith("Computer control runtime is unavailable: "))),
                "Computer status lost the configured disabled metadata or session boundary.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_COMPUTER_STATUS_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    # This is the original Work with the committed replacement. Its implicit
    # alias and recovered plan must survive owner loss. Snapshot runs inside
    # the same child and cannot satisfy this independent Context join.
    context = call(210, "tools/call", {"name": "relai_work", "arguments": {
        "action": "context", "work_id": work, "bootstrap": "compact",
    }}, canonical=True)["structuredContent"]
    bootstrap = context.get("bootstrap", {})
    require(context.get("ok") is True and context.get("work_id") == work and context.get("workspace") == PROJECT_ALIAS
            and context.get("identity") == "work_session" and context.get("title") == "Installed Read route fixture"
            and context.get("workspaceBinding") == {"alias": PROJECT_ALIAS} and bootstrap.get("mode") == "compact"
            and bootstrap.get("recoveredTask", {}).get("plan") == expected_plan
            and not any(key in bootstrap for key in ("manifestContents", "root", "files", "snapshotProgress", "skills")),
            "Installed Work Context lost its Work binding, retained plan, or compact projection.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_CONTEXT_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for body in inspect_bodies(220, symbol_args):
        generation = body.get("index", {}).get("generation")
        definitions = body.get("definitions", [])
        references = body.get("references", [])
        require(body.get("ok") is True and body.get("action") == "symbol" and body.get("workspace") == PROJECT_ALIAS
                and type(generation) is int and generation > 0
                and body.get("definitionCount") == len(definitions) == 1
                and definitions[0].get("name") == symbol_args["symbol"]
                and definitions[0].get("path") == symbol_file.name and definitions[0].get("line") == 1
                and definitions[0].get("sourceSha256") == hashlib.sha256(symbol_source).hexdigest()
                and body.get("referenceCount") == len(references) and body.get("callCount") == 1
                and any(row.get("path") == symbol_file.name and row.get("line") == 2
                        and row.get("classification") == "call" for row in references)
                and body.get("truncated") is False and str(project) not in json.dumps(body)
                and not any(key in body for key in ("symbolLookup", "rootIdentity", "secondaryIdentities",
                                                     "principal", "observation", "ordinal")),
                "Inspect symbol did not return the indexed definition and structural call.")
    require(symbol_file.read_bytes() == symbol_source, "Inspect changed the indexed source.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_SYMBOL_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    prove_selected_deb_stop(call, tool, work, node_pid)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_WORK_STOP_OWNER_LOSS=same-app authenticated denied restored", flush=True)

    # The exact installed provider must answer the public request. Its
    # subprocess is not the dispatch witness: retain the same pinned Rust
    # child, operation ID, Work scope and private trace as every other Inspect.
    for body in inspect_bodies(260, hover_args):
        authority = body.get("intelligence", {})
        require(body.get("ok") is True and body.get("workspace") == PROJECT_ALIAS and body.get("action") == "hover"
                and authority.get("primary") == "typescript-native" and authority.get("authority") == "language-server"
                and authority.get("fallbackUsed") is False and not body.get("definitions")
                and "function relaiInstalledSymbol(): number" in body.get("hover", {}).get("text", "")
                and not any(key in body for key in ("fallbackResultKind", "indexResult", "rootIdentity", "slot"))
                and str(project) not in json.dumps(body), "Inspect Hover did not return the installed typed result.")
    require(symbol_file.read_bytes() == symbol_source, "Inspect Hover changed the source.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_HOVER_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    # The indexed request wins over an unsupported explicit location. The
    # second call has only a location and must preserve both TS locations.
    for body in inspect_bodies(270, {**references_symbol, "workspace": PROJECT_ALIAS}):
        rows = body.get("items", [])
        definitions = body.get("definitions", [])
        authority = body.get("intelligence", {})
        generation = body.get("index", {}).get("generation")
        require(body.get("ok") is True and body.get("action") == "references"
                and body.get("workspace") == PROJECT_ALIAS and type(generation) is int and generation > 0
                and authority.get("primary") == "relai-native" and authority.get("fallbackUsed") is False
                and body.get("matchCount") == body.get("referenceCount") == len(rows) == 1
                and body.get("callCount") == 1 and body.get("truncated") is False
                and rows[0].get("path") == symbol_file.name and rows[0].get("line") == 2
                and rows[0].get("classification") == "call" and len(definitions) == 1
                and definitions[0].get("name") == symbol_args["symbol"] and definitions[0].get("line") == 1
                and definitions[0].get("path") == symbol_file.name
                and not any(key in body for key in ("definitionCount", "references", "rootIdentity", "slot", "ordinal"))
                and str(project) not in json.dumps(body), "References did not resolve the admitted indexed symbol.")
    for body in inspect_bodies(274, references_location):
        rows = body.get("items", [])
        authority = body.get("intelligence", {})
        require(body.get("ok") is True and body.get("action") == "references"
                and body.get("workspace") == PROJECT_ALIAS and authority.get("primary") == "typescript-native"
                and authority.get("authority") == "language-server" and authority.get("fallbackUsed") is False
                and body.get("matchCount") == body.get("referenceCount") == len(rows) == 2
                and body.get("callCount") == 0 and body.get("truncated") is False
                and [(row.get("path"), row.get("line"), row.get("column")) for row in rows]
                    == [(symbol_file.name, 1, 17), (symbol_file.name, 2, 1)]
                and not any(key in body for key in ("definitions", "index", "rootIdentity", "slot", "ordinal"))
                and str(project) not in json.dumps(body), "References clipped or changed the installed provider answer.")
    require(symbol_file.read_bytes() == symbol_source, "References changed the inspected source.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_REFERENCES_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for body in inspect_bodies(290, definition_args):
        locations = body.get("definitions", [])
        native = body.get("nativeDefinitions", [])
        intelligence = body.get("intelligence", {})
        require(body.get("ok") is True and body.get("action") == "definition"
                and body.get("workspace") == PROJECT_ALIAS and body.get("definitionCount") == len(locations) == 1
                and locations[0].get("path") == symbol_file.name and locations[0].get("line") == 1
                and locations[0].get("column") == 17 and locations[0].get("provider") == "lsp"
                and len(native) == 1 and native[0].get("name") == symbol_args["symbol"]
                and native[0].get("path") == symbol_file.name and native[0].get("line") == 1
                and native[0].get("sourceSha256") == hashlib.sha256(symbol_source).hexdigest()
                and intelligence.get("primary") == "typescript-native"
                and intelligence.get("authority") == "language-server"
                and intelligence.get("fallbackUsed") is False and str(project) not in json.dumps(body)
                and not any(k in body for k in ("locations", "indexResult", "principal", "anchor", "ordinal")),
                "Inspect definition did not resolve the call through the installed provider and native index.")
    require(symbol_file.read_bytes() == symbol_source, "Definition changed its source.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_DEFINITION_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for body in inspect_bodies(310, implementation_args):
        locations = body.get("implementations", [])
        intelligence = body.get("intelligence", {})
        require(body.get("ok") is True and body.get("action") == "implementation"
                and body.get("workspace") == PROJECT_ALIAS and body.get("implementationCount") == len(locations) == 1
                and locations[0].get("path") == symbol_file.name and locations[0].get("line") == 1
                and locations[0].get("column") == 17 and locations[0].get("provider") == "lsp"
                and intelligence.get("primary") == "typescript-native"
                and intelligence.get("authority") == "language-server"
                and intelligence.get("fallbackUsed") is False and str(project) not in json.dumps(body)
                and not any(k in body for k in ("nativeDefinitions", "definitionCount", "definitions", "locations",
                                                "indexResult", "principal", "anchor", "ordinal")),
                "Inspect implementation did not resolve the call through the installed provider.")
    require(symbol_file.read_bytes() == symbol_source, "Implementation changed its source.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_IMPLEMENTATION_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    prove_selected_deb_cancel(call, tool, state)
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_WORK_CANCEL_OWNER_LOSS=same-app authenticated denied unchanged-plan", flush=True)

    # The service is fresh and no browser is started by this metadata check.
    for number, scope in ((340, {"workspace": PROJECT_ALIAS}), (341, {"work_id": fresh})):
        result = call(number, "tools/call", {"name": "relai_browser", "arguments": {
            "action": "status", **scope,
        }}, canonical=True)
        body = result.get("structuredContent", {})
        require(body.get("ok") is True and body.get("action") == "status" and body.get("workspace") == PROJECT_ALIAS
                and type(body.get("activeSessionCount")) is int and body["activeSessionCount"] == 0
                and body.get("sessions", []) == []
                and not any(k in body for k in ("sessionId", "tabs", "handoff", "profile", "slot", "ordinal")),
                "Browser status did not return the empty attributed session inventory.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_BROWSER_STATUS_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    prove_selected_deb_completion(call, node_pid, owner)
    for body in inspect_bodies(370, trace_args):
        generation = body.get("index", {}).get("generation")
        definitions = body.get("definitions", [])
        callers = body.get("directCallers", [])
        require(body.get("ok") is True and body.get("action") == "trace" and body.get("workspace") == PROJECT_ALIAS
                and type(generation) is int and generation > 0 and body.get("truncated") is False
                and body.get("definitionPaths") == body.get("recommendedReadOrder") == [symbol_file.name]
                and body.get("summary") == {"definitions": 1, "directCalls": 1, "imports": 0,
                                            "impactedPaths": 1, "affectedTests": 0}
                and len(definitions) == 1 and definitions[0].get("name") == symbol_args["symbol"]
                and definitions[0].get("path") == symbol_file.name and definitions[0].get("line") == 1
                and definitions[0].get("sourceSha256") == hashlib.sha256(symbol_source).hexdigest()
                and len(callers) == 1 and callers[0].get("path") == symbol_file.name
                and callers[0].get("line") == 2 and callers[0].get("classification") == "call"
                and [row.get("path") for row in body.get("indirectImpact", [])] == [symbol_file.name]
                and str(project) not in json.dumps(body)
                and not any(k in body for k in ("traceLookup", "rootIdentity", "secondaryIdentities",
                                                "principal", "observation", "ordinal")),
                "Inspect Trace did not return the same-generation definition, caller and read order.")
    require(symbol_file.read_bytes() == symbol_source, "Trace changed its source.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_TRACE_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for body in inspect_bodies(380, impact_args):
        generation = body.get("index", {}).get("generation")
        definitions = body.get("definitions", [])
        calls = body.get("calls", [])
        require(body.get("ok") is True and body.get("action") == "impact" and body.get("workspace") == PROJECT_ALIAS
                and type(generation) is int and generation > 0
                and body.get("seeds") == [symbol_file.name] and body.get("impactedPathCount") == 1
                and body.get("impactedPaths") == [{"path": symbol_file.name, "depth": 0, "reason": "seed"}]
                and len(definitions) == 1 and definitions[0].get("name") == symbol_args["symbol"]
                and definitions[0].get("path") == symbol_file.name and len(calls) == 1
                and calls[0].get("path") == symbol_file.name and calls[0].get("classification") == "call"
                and calls[0].get("line") == 2 and calls[0] in body.get("references", [])
                and body.get("referenceCount") == len(body["references"]) and body.get("truncated") is False
                and str(project) not in json.dumps(body) and not any(key in body for key in
                    ("impactLookup", "rootIdentity", "secondaryIdentities", "observation", "ordinal", "learnedCount")),
                "Inspect Impact did not preserve the graph seed, structural call or scoped result.")
    require(symbol_file.read_bytes() == symbol_source, "Impact changed its source.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_IMPACT_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for body in inspect_bodies(390, related_args):
        files = body.get("files", [])
        require(body.get("ok") is True and body.get("action") == "related" and body.get("workspace") == PROJECT_ALIAS
                and body.get("index", {}).get("generation", 0) > 0 and body.get("matchCount", 0) >= 1
                and len(files) == 1 and files[0].get("path") == symbol_file.name
                and "tree-sitter" in files[0].get("providers", [])
                and "exact-symbol:" + related_args["query"] in files[0].get("reasons", [])
                and files[0].get("score", 0) >= 0.08 and body.get("strategy", "").endswith("fts5-tree-sitter-graph")
                and [(s.get("line"), s.get("text")) for s in files[0].get("snippets", [])]
                == list(enumerate(symbol_source.decode().splitlines(), start=1))
                and body.get("intelligence", {}).get("primary") == "relai-native" and str(project) not in json.dumps(body)
                and not any(k in body or k in files[0] for k in ("lists", "slot", "contributors", "principal", "ordinal")),
                "Inspect Related did not rank the admitted symbol and its source lines.")
    require(symbol_file.read_bytes() == symbol_source, "Related changed the source.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_RELATED_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for body in inspect_bodies(410, audit_args):
        report, readiness = body.get("architecture", {}), body.get("readiness", {})
        idx = body.get("index", {})
        require(body.get("ok") is True and body.get("action") == "audit" and body.get("workspace") == PROJECT_ALIAS
                and idx.get("generation", 0) > 0 and idx.get("cacheHit") is True
                and report.get("strategy") == "audit-fast"
                and report.get("stale") is bool(idx.get("stale"))
                and report.get("backgroundRefresh") is bool(idx.get("backgroundRefresh"))
                and report.get("analyzedFileCount", 0) == body.get("summary", {}).get("analyzedFiles", 0) > 0
                and any(item.get("path") == symbol_file.name for item in body.get("entryPoints", []))
                and readiness.get("diagnosticsExecuted") is False and readiness.get("diagnosticCommands") == [
                    {"key": "make:Doctor", "command": "make Doctor"}, {"key": "make:lint", "command": "make lint"}]
                and body.get("intelligence", {}).get("primary") == "relai-native"
                and not any(k in body or k in readiness for k in ("graph", "facts", "commands", "ordinal", "auditSource",
                                                                  "principal", "languageServers")),
                "Inspect Audit did not preserve the cached graph and non-executing diagnostic controls.")
    require(makefile.read_bytes() == targets and symbol_file.read_bytes() == symbol_source,
            "Inspect Audit changed its inputs.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_AUDIT_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for body in inspect_bodies(420, architecture_args):
        layout, summary = body.get("architecture", {}), body.get("summary", {})
        entry = next((row for row in body.get("entryPoints", []) if row.get("path") == symbol_file.name), {})
        hot = next((row for row in body.get("hotspots", []) if row.get("path") == symbol_file.name), {})
        require(body.get("ok") is True and body.get("action") == "architecture" and body.get("workspace") == PROJECT_ALIAS
                and body.get("index", {}).get("generation", 0) > 0 and layout.get("strategy") == "bounded-file-graph"
                and layout.get("analyzedFileCount", 0) == summary.get("analyzedFiles", 0) > 0
                and layout.get("analyzedEdgeCount", -1) == summary.get("edges", -1) >= 0
                and entry.get("score", 0) >= 3 and "repository-root" in entry.get("reasons", [])
                and hot.get("symbolCount", 0) >= 1 and hot.get("score", 0) > 0
                and any("(root)" in row.get("modules", []) for row in body.get("layers", []))
                and body.get("intelligence", {}).get("primary") == "relai-native" and str(project) not in json.dumps(body)
                and not any(k in body or k in entry or k in hot for k in ("graph", "ordinal", "slot", "labels", "principal")),
                "Inspect Architecture did not analyze the admitted module and its ranked files.")
    require(symbol_file.read_bytes() == symbol_source, "Architecture changed the source.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_INSPECT_ARCHITECTURE_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    for body in inspect_bodies(430, semantic_args, name="relai_search"):
        rows = body.get("results", [])
        require(body.get("ok") is True and body.get("workspace") == PROJECT_ALIAS
                and body.get("index", {}).get("generation", 0) > 0 and body.get("neuralEmbeddings") is False
                and body.get("strategy", "").startswith("local-hybrid-")
                and body.get("strategy", "").endswith("fts5-tree-sitter-graph-graph-diffusion")
                and body.get("resultCount", 0) >= 1 and len(rows) == 1 and rows[0].get("path") == symbol_file.name
                and "tree-sitter" in rows[0].get("providers", [])
                and "exact-symbol:" + semantic_args["query"] in rows[0].get("reasons", [])
                and rows[0].get("snippets") and str(project) not in json.dumps(body)
                and not any(k in body or k in rows[0] for k in
                            ("generations", "positions", "lists", "slot", "ordinal", "principal", "contributors")),
                "Semantic search did not return the admitted generation and exact indexed winner.")
    require(symbol_file.read_bytes() == symbol_source, "Semantic search changed its input.")
    if WITHHELD_OBSERVER_ORIGIN is not None:
        print("RELAI_INSTALLED_DEB_SEARCH_SEMANTIC_OWNER_LOSS=same-app authenticated denied restored", flush=True)
    prove_selected_deb_begin(call, node_pid, owner, state)
    prove_selected_deb_computer_stop(call, tool, project, state, node_pid, owner)
    prove_selected_deb_ui_stop(call, node_pid, owner, fresh, work)
    prove_selected_deb_browser_start(call, node_pid, owner, fresh, work)
    prove_selected_deb_browser_tabs(call, node_pid, owner, fresh, work, project, state)
    prove_selected_deb_computer_approve(call, tool, project, state, node_pid, owner, displays_work=fresh)
    return (observations, pending_start, pending_exec, first_window), fresh


def app_is_alive(pidfd):
    return not select.select([pidfd], [], [], 0)[0]


def digest(file):
    with file.open("rb") as body:
        return hashlib.file_digest(body, "sha256").hexdigest()


def terminate(process):
    if process.poll() is not None:
        return
    process.terminate()
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=5)


def visible_texts(app, expected=EXPECTED_TEXT, *, stop_after=None):
    # Timeout readback can match extra text during the existing traversal;
    # it must never visit an additional node after the original stop point.
    stop_after = expected if stop_after is None else stop_after
    seen = set()
    pending = [app]
    for _ in range(400):
        if not pending:
            break
        node = pending.pop()
        if node is None:
            continue
        states = node.get_state_set()
        if states.contains(Atspi.StateType.VISIBLE) and states.contains(Atspi.StateType.SHOWING):
            name = node.get_name() or ""
            seen.update(match_ui(name, expected))
            text = node.get_text_iface()
            if text is not None:
                # PyGI returns an Accessible wrapper here; its get_text() is
                # an interface accessor, not the Text method that reads a range.
                length = Atspi.Text.get_character_count(text)
                if length > 0:
                    content = Atspi.Text.get_text(text, 0, min(length, 4096)) or ""
                    seen.update(match_ui(content, expected))
        if stop_after <= seen:
            break
        pending.extend(node.get_child_at_index(i) for i in range(min(node.get_child_count(), 64)))
    return seen


def wait_for_ui(pid, pidfd, expected=EXPECTED_TEXT, timeout=45, *, match_any=False, timeout_readback=None):
    deadline = time.monotonic() + timeout
    readback_text = timeout_readback or {}
    observed_text = expected | readback_text.keys() if readback_text else expected
    last_readback = "not-observed"
    while time.monotonic() < deadline:
        require(app_is_alive(pidfd), "Installed desktop exited before the dashboard rendered.")
        try:
            desktop = Atspi.get_desktop(0)
            if desktop is None:
                time.sleep(0.25)
                continue
            for i in range(desktop.get_child_count()):
                app = desktop.get_child_at_index(i)
                if app and app.get_process_id() == pid:
                    if readback_text:
                        visible = visible_texts(app, observed_text, stop_after=expected)
                    else:
                        visible = visible_texts(app, expected)
                    matched = visible & expected
                    if (match_any and matched) or (not match_any and matched == expected):
                        return
                    if readback_text:
                        states = {readback_text[text] for text in visible & readback_text.keys()}
                        last_readback = next(iter(states)) if len(states) == 1 else (
                            "ambiguous" if states else "unclassified"
                        )
        except GLib.Error:
            pass  # a widget may have changed during a refresh; retry within the deadline
        time.sleep(0.25)
    failure = RuntimeError("The installed WebView did not show the expected native dashboard state.")
    if readback_text:
        # Only fixed caller-provided labels from the same bounded PID-scoped
        # scan. Never log accessible names, text, URLs or diagnostics verbatim.
        failure.add_note(f"Last mounted Settings readback: {last_readback}.")
    raise failure


def prepare_directory_handler(home, env):
    # An isolated registered OS handler, not an injected app command. Refuse
    # to click until GIO independently confirms that this fixture is selected.
    applications = home / "data" / "applications"
    applications.mkdir()
    name = "relai-fixture-directory.desktop"
    helper = home / "capture_folder.py"
    receipt = home / "opened.json"
    helper.write_text("import json, pathlib, sys\n"
                      "f = pathlib.Path(__file__).with_name('opening.json')\n"
                      "with f.open('x') as writer: json.dump(sys.argv[1:], writer)\n"
                      "f.rename(f.with_name('opened.json'))\n")
    (applications / name).write_text(
        f'[Desktop Entry]\nType=Application\nName=Isolated folder witness\n'
        f'Exec=/usr/bin/python3 -I "{helper}" %f\nMimeType=inode/directory;\nNoDisplay=true\n')
    (applications / "mimeinfo.cache").write_text(f"[MIME Cache]\ninode/directory={name};\n")
    (home / "config" / "mimeapps.list").write_text(f"[Default Applications]\ninode/directory={name};\n")
    subprocess.run(["/usr/bin/python3", "-I", "-c",
                    "from gi.repository import Gio; import sys; "
                    "assert Gio.AppInfo.get_default_for_type('inode/directory', False).get_id() == sys.argv[1]",
                    name], env=env, check=True, timeout=5)
    return receipt


def find_accessible_control(pid, target, role=None, *, prefix=False):
    role = Atspi.Role.PUSH_BUTTON if role is None else role
    desktop = Atspi.get_desktop(0)
    if desktop is None:
        return None
    for app_index in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(app_index)
        if not app or app.get_process_id() != pid:
            continue
        pending = [app]
        for _ in range(400):
            if not pending:
                break
            node = pending.pop()
            if node is None:
                continue
            name = node.get_name() or ""
            if (name.startswith(target) if prefix else name == target) and node.get_role() == role:
                states = node.get_state_set()
                if states.contains(Atspi.StateType.VISIBLE) and states.contains(Atspi.StateType.SHOWING):
                    return node
            pending.extend(node.get_child_at_index(i) for i in range(min(node.get_child_count(), 64)))
    return None


def wait_for_accessible_control(pid, pidfd, target, timeout, *, role=None):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        require(app_is_alive(pidfd), "The installed desktop exited before an action was available.")
        try:
            control = find_accessible_control(pid, target, role)
            if control is not None:
                return control
        except GLib.Error:
            pass
        time.sleep(0.2)
    raise RuntimeError(f"The installed dashboard did not offer {target}.")


def click_accessible_control(node):
    action = node.get_action_iface()
    actions = [i for i in range(Atspi.Action.get_n_actions(action))
               if (Atspi.Action.get_action_name(action, i) or "").lower() in ("click", "press", "activate", "jump")] if action else []
    require(actions and Atspi.Action.do_action(action, actions[0]), "Could not activate the installed dashboard control.")


def prove_project_folder(pid, pidfd, project, receipt):
    if RELEASE_INPUT:
        require(not os.path.lexists(SERVICE_ROOT / "src/http/desktop-project-rust-bridge.js"),
                "The installed native project folder proof still has the Electron bridge.")
    button = find_accessible_control(pid, f"Open project folder for {PROJECT_ALIAS}")
    require(button is not None, "Configured project folder action missing from installed WebView.")
    click_accessible_control(button)
    deadline = time.monotonic() + 8
    while not receipt.is_file():
        require(app_is_alive(pidfd) and time.monotonic() < deadline,
                "No directory handler acknowledged the installed desktop action.")
        time.sleep(0.05)
    require(json.loads(receipt.read_text()) == [str(project)], "File manager received another path.")
    print("RELAI_INSTALLED_DEB_PROJECT_FOLDER=selected-primary-only", flush=True)


def prove_native_git_status(pid, pidfd):
    require(not os.path.lexists(SERVICE_ROOT / "src/core/desktopGitVersionProbe.js"),
            "The installed native Git proof still has the Electron bridge.")
    stock = subprocess.run(["/usr/bin/git", "--version"], env={}, cwd="/", check=True,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=5)
    require(not stock.stderr and re.fullmatch(rb"git version [0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}"
            rb"(?:\.(?:rc)?[0-9]{1,4})?\n", stock.stdout),
            "The disposable host did not provide a canonical system Git version.")
    link = wait_for_accessible_control(pid, pidfd, "Troubleshooting", 10, role=Atspi.Role.LINK)
    click_accessible_control(link)
    wait_for_ui(pid, pidfd, {"Git CLI", "1 of 1 passed", stock.stdout.decode("ascii").rstrip("\n")}, timeout=10)
    print("RELAI_INSTALLED_DEB_NATIVE_GIT=troubleshooting system-version no-electron-bridge", flush=True)


def install_disposable_browser_xauthority(home, env):
    try:
        stage_disposable_browser_xauthority(home, env)
    except OSError:
        raise RuntimeError("The disposable Browser Tabs authority could not be staged.") from None


def stage_disposable_browser_xauthority(home, env):
    # The app-owned Node service preserves DISPLAY but drops XAUTHORITY.
    # Supply only this fixture display's one cookie through its private HOME.
    require_disposable_ci()
    display = env.get("DISPLAY", "")
    match = re.fullmatch(r":([0-9]{1,5})(?:\.0)?", display)
    authority = Path(env.get("XAUTHORITY", ""))
    home_info = home.lstat()
    runner_temp = Path(os.environ["RUNNER_TEMP"])
    require(match is not None and home.is_absolute() and home.resolve(strict=True) == home
            and home != Path.home() and env.get("HOME") == str(home)
            and (home.name.startswith("relai-ci-installed-") or
                 (home.name == "home" and home.parent.name.startswith("relai-linux-deb-proof-")))
            and stat.S_ISDIR(home_info.st_mode) and stat.S_IMODE(home_info.st_mode) == 0o700
            and home_info.st_uid == os.geteuid() and authority.is_absolute()
            # The child verifier may override TMPDIR after xvfb-run starts.
            and authority.resolve(strict=True) == authority
            and (authority.is_relative_to("/tmp") or authority.is_relative_to(runner_temp))
            and authority.name == "Xauthority" and authority.parent.name.startswith("xvfb-run."),
            "Browser Tabs requires the isolated CI Xvfb authority and a disposable service home.")
    info = authority.lstat()
    parent = authority.parent.lstat()
    socket_info = Path("/tmp/.X11-unix").joinpath("X" + match[1]).lstat()
    require(stat.S_ISDIR(parent.st_mode) and stat.S_IMODE(parent.st_mode) == 0o700
            and parent.st_uid == os.geteuid()
            and stat.S_ISREG(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o600
            and info.st_uid == os.geteuid() and info.st_nlink == 1 and 0 < info.st_size <= 4096
            and stat.S_ISSOCK(socket_info.st_mode) and socket_info.st_uid == os.geteuid(),
            "Browser Tabs display authority or socket did not belong to the isolated fixture.")
    try:
        result = subprocess.run(["/usr/bin/xauth", "-i", "-f", str(authority), "extract", "-", display],
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                timeout=3, check=False, env=env)
    except subprocess.TimeoutExpired:
        raise RuntimeError("The disposable Browser Tabs display authority could not be read.") from None
    receipt = result.stdout
    require(result.returncode == 0 and authority.lstat().st_ino == info.st_ino
            and authority.lstat().st_dev == info.st_dev,
            "Browser Tabs did not find one local Xvfb authorization record.")
    require_disposable_x11_record(receipt, match[1].encode())
    target = home / ".Xauthority"
    fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as stream:
        stream.write(receipt)
    service_env = {key: value for key, value in env.items() if key != "XAUTHORITY"}
    try:
        test = subprocess.run(["/usr/bin/xdpyinfo", "-display", display], env=service_env,
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                              timeout=3, check=False)
    except subprocess.TimeoutExpired:
        raise RuntimeError("The disposable Browser Tabs display could not be reached.") from None
    require(test.returncode == 0, "The service-home X11 cookie did not authorize the disposable display.")


def require_disposable_x11_record(receipt, display_number):
    require(2 <= len(receipt) <= 4096 and receipt[:2] == b"\x01\x00",
            "Invalid local Xvfb authorization record.")
    fields, offset = [], 2
    for _ in range(4):
        require(offset + 2 <= len(receipt), "Invalid disposable X11 authorization record.")
        size = int.from_bytes(receipt[offset:offset + 2], "big")
        offset += 2
        require(offset + size <= len(receipt), "Invalid disposable X11 authorization record.")
        fields.append(receipt[offset:offset + size])
        offset += size
    address, number, protocol, cookie = fields
    require(offset == len(receipt) and address and number == display_number
            and protocol == b"MIT-MAGIC-COOKIE-1" and len(cookie) == 16,
            "Invalid single-display Xvfb authorization record.")


def wait_for_deb_openbox(process, env, *, timeout=10, run=subprocess.run,
                         clock=time.monotonic, sleep=time.sleep):
    """Wait for the owned Openbox child and its usable EWMH client list."""
    deadline = clock() + timeout
    stage = "manager-name"

    def probe(option):
        remaining = deadline - clock()
        if remaining <= 0:
            raise RuntimeError(f"Disposable X11 readiness timed out (stage={stage}).")
        try:
            return run(["wmctrl", option], env=env, text=True, capture_output=True,
                       timeout=remaining, check=False)
        except subprocess.TimeoutExpired:
            raise RuntimeError(f"Disposable X11 readiness probe timed out (stage={stage}).") from None

    def require_live():
        code = process.poll()
        if code is not None:
            raise RuntimeError(f"Disposable Openbox exited before readiness (exit={code}).")

    while clock() < deadline:
        require_live()
        stage = "manager-name"
        manager = probe("-m")
        if manager.returncode == 0:
            names = [line for line in manager.stdout.splitlines() if line.startswith("Name: ")]
            if names == ["Name: Openbox"]:
                stage = "client-list"
                client_list = probe("-lp")
                if client_list.returncode == 0:
                    require_live()
                    if clock() < deadline:
                        return
                    break
                # Openbox can report its name before publishing _NET_CLIENT_LIST.
                lines = (client_list.stderr + "\n" + client_list.stdout).splitlines()
                if client_list.returncode != 1 or "Cannot get client list properties." not in lines:
                    raise RuntimeError(f"Disposable X11 client-list probe failed (exit={client_list.returncode}).")
            elif any(name != "Name: N/A" for name in names):
                raise RuntimeError("Disposable X11 reported an unexpected window manager.")
        delay = deadline - clock()
        if delay > 0:
            sleep(min(0.1, delay))
    require_live()
    raise RuntimeError(f"Disposable X11 readiness timed out (stage={stage}).")


def managed_windows(env):
    rows = subprocess.check_output(["wmctrl", "-lp"], env=env, text=True, timeout=5).splitlines()
    return [(int(parts[0], 16), int(parts[2])) for row in rows if (parts := row.split(maxsplit=4))
            and len(parts) >= 4 and re.fullmatch(r"0x[0-9a-fA-F]+", parts[0]) and parts[2].isdigit()]


def prove_duplicate_activation(pid, pidfd, env, home):
    # Observe only the private Xvfb server already owned by this test. The
    # server's ICCCM iconify and EWMH properties are independent of the app.
    x11 = ctypes.CDLL("libX11.so.6")
    p, u, i = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int
    for name, result, args in (
        ("XOpenDisplay", p, [ctypes.c_char_p]),
        ("XCloseDisplay", i, [p]),
        ("XDefaultScreen", i, [p]),
        ("XRootWindow", u, [p, i]),
        ("XInternAtom", u, [p, ctypes.c_char_p, i]),
        ("XIconifyWindow", i, [p, u, i]),
        ("XFlush", i, [p]),
        ("XFree", i, [p]),
        ("XGetWindowProperty", i, [p, u, u, ctypes.c_long, ctypes.c_long, i, u,
                                   ctypes.POINTER(u), ctypes.POINTER(i), ctypes.POINTER(u),
                                   ctypes.POINTER(u), ctypes.POINTER(p)]),
    ):
        getattr(x11, name).restype = result
        getattr(x11, name).argtypes = args
    display = x11.XOpenDisplay(os.fsencode(env["DISPLAY"]))
    require(display, "Could not observe the disposable X11 server.")
    try:
        windows = managed_windows(env)
        require(len(windows) == 1 and windows[0][1] == pid and app_is_alive(pidfd),
                "Expected exactly one test-owned window before the duplicate launch.")
        original = windows[0][0]
        screen = x11.XDefaultScreen(display)
        root = x11.XRootWindow(display, screen)

        def atom(name):
            return x11.XInternAtom(display, name, 0)

        active_atom, state_atom, hidden = map(atom, (b"_NET_ACTIVE_WINDOW", b"_NET_WM_STATE",
                                                     b"_NET_WM_STATE_HIDDEN"))

        def property32(window, name, expected_type):
            actual, fmt, count, remaining, data = u(), i(), u(), u(), p()
            status = x11.XGetWindowProperty(display, window, name, 0, 64, 0, expected_type,
                                           ctypes.byref(actual), ctypes.byref(fmt), ctypes.byref(count),
                                           ctypes.byref(remaining), ctypes.byref(data))
            try:
                require(status == 0 and remaining.value == 0
                        and (actual.value == 0 or (actual.value == expected_type and fmt.value == 32)),
                        "Unexpected X11 window-state property.")
                return tuple(ctypes.cast(data, ctypes.POINTER(u))[0:count.value]) if count.value else ()
            finally:
                if data.value:
                    x11.XFree(data)

        def is_hidden():
            return hidden in property32(original, state_atom, 4)  # XA_ATOM

        def is_active():
            return property32(root, active_atom, 33) == (original,)  # XA_WINDOW

        require(not is_hidden() and x11.XIconifyWindow(display, original, screen),
                "Could not request normal minimization on the test window.")
        x11.XFlush(display)
        deadline = time.monotonic() + 3
        while not is_hidden() or is_active():
            require(app_is_alive(pidfd) and time.monotonic() < deadline,
                    "The original window did not minimize and lose native focus.")
            time.sleep(0.05)

        duplicate_profile = home / "unopened-duplicate-profile"
        duplicate_profile.mkdir(mode=0o700)
        duplicate_env = dict(env, HOME=str(duplicate_profile))
        for key in ("CONFIG", "DATA", "STATE", "CACHE"):
            duplicate_env[f"XDG_{key}_HOME"] = str(duplicate_profile / key.lower())
        # Keep the same explicitly scoped D-Bus/display. Different profile
        # roots are only sentinels: they must remain empty on a duplicate.
        duplicate = subprocess.Popen([BINARY], env=duplicate_env, cwd=home,
                                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                     stderr=subprocess.DEVNULL)
        try:
            deadline = time.monotonic() + 8
            while True:
                require(app_is_alive(pidfd) and managed_windows(env) == [(original, pid)],
                        "Duplicate launch replaced or added an installed window.")
                status = duplicate.poll()
                require(status in (None, 0), "Duplicate installed executable did not exit normally.")
                require(not any(duplicate_profile.iterdir()), "Duplicate launch wrote a second profile.")
                if status == 0 and not is_hidden() and is_active():
                    return original
                require(time.monotonic() < deadline,
                        "The duplicate did not exit and focus the same restored installed window.")
                time.sleep(0.05)
        finally:
            terminate(duplicate)
    finally:
        x11.XCloseDisplay(display)


def request_normal_close(pid, pidfd, env, expected_window):
    # The X11 window manager delivers its normal WM_DELETE_WINDOW path.
    # A forced kill or disconnected X server cannot satisfy the test.
    require(managed_windows(env) == [(expected_window, pid)],
            "Expected the original installed window before the close.")
    require(app_is_alive(pidfd), "The observed window lost its owner before the close request.")
    requested_at = time.monotonic()
    subprocess.run(["wmctrl", "-ic", hex(expected_window)], env=env, check=True, timeout=5)
    return requested_at


def prove_retired_node_connector_publisher(home, verify, archived_root):
    publisher = verify(archived_root)
    require(verify(SERVICE_ROOT) == publisher, "The installed connector publisher differs from the exact archive.")
    # Contrast with the normal app's --no-profile-write argv. Even an
    # explicit nonzero alternate port on the private bundled service (no
    # no-write option or env) cannot repoint the disposable saved record.
    with tempfile.TemporaryDirectory(prefix="connector-publisher-", dir=home) as temporary:
        scratch = Path(temporary).resolve()
        state = scratch / ".rel-ai-mcp"
        state.mkdir(mode=0o700)
        config, credentials, profile = (state / name for name in ("config.json", ".env", "connection.json"))
        token = secrets.token_hex(32)
        config.write_text(json.dumps({"version": 7, "stateDir": str(state), "workspaces": {},
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""}}) + "\n")
        credentials.write_text("REL_AI_MCP_TOKEN=" + token + "\nREL_AI_MCP_LOCAL_ONLY=1\n")
        profile.write_text(json.dumps({"host": LOOPBACK, "port": SERVICE_PORT, "configPath": str(config),
            "tunnelId": "", "tunnelProvider": "openai-secure-mcp", "updatedAt": "2000-01-01T00:00:00.000Z"}) + "\n")
        for path in (config, credentials, profile):
            path.chmod(0o600)

        def stamp():
            info = profile.lstat()
            return (digest(profile), info.st_dev, info.st_ino, info.st_mode, info.st_nlink,
                    info.st_mtime_ns, info.st_ctime_ns, os.path.lexists(profile.with_suffix(".json.bak")))

        original = stamp()
        with closing(socket.socket()) as reservation:
            reservation.bind((LOOPBACK, 0))
            port = reservation.getsockname()[1]
        require(0 < port <= 65535 and port != SERVICE_PORT, "Invalid throwaway connector listener port.")
        env = {"HOME": str(scratch), "TMPDIR": str(scratch), "PATH": "/usr/bin:/bin", "LC_ALL": "C",
               "REL_AI_MCP_CONFIG": str(config), "REL_AI_MCP_STATE_DIR": str(state),
               "REL_AI_MCP_PARENT_CONTROL": "1"}
        with subprocess.Popen([SERVICE_NODE, SERVICE_ENTRY, "--host", LOOPBACK, "--port", str(port)],
                              cwd=SERVICE_ROOT, env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as service:
            try:
                deadline = time.monotonic() + 12
                while True:
                    require(service.poll() is None and time.monotonic() < deadline,
                            "The throwaway alternate-port connector service did not become ready.")
                    try:
                        status, _ = local_service_request("GET", "/health", local_port=port)
                        if status == 200:
                            break
                    except ConnectionRefusedError:
                        pass
                    time.sleep(0.05)
                prove_local_service_access(token, local_port=port)
                require(stamp() == original, "The installed Node service republished the saved connector.")
                service.stdin.write(b"shutdown\n")
                service.stdin.close()
                require(service.wait(timeout=14) == 0, "The alternate-port service did not drain normally.")
                require(stamp() == original, "The installed Node shutdown changed the saved connector.")
            finally:
                terminate(service)
        with closing(socket.socket()) as probe:
            probe.settimeout(1)
            require(probe.connect_ex((LOOPBACK, port)) == errno.ECONNREFUSED,
                    "The alternate-port connector service is still listening.")
    return publisher


def prove_retired_node_local_setup(home, archive_extract):
    require_disposable_ci()
    info = home.lstat()
    require(RELEASE_INPUT and home != Path.home() and home.resolve(strict=True) == home
            and stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o700,
            "The retired local setup check needs a private throwaway Debian release profile.")
    state = home / ".rel-ai-mcp"
    require(not os.path.lexists(state), "The retired local setup profile must start pristine.")
    require_service_port_closed()
    packager = runpy.run_path(str(Path(__file__).with_name("package-native-desktop-linux.py")))
    archived_root = archive_extract / SERVICE_ROOT.relative_to("/")
    verify = packager["verify_released_local_setup_payload"]
    entry_sha = verify(archived_root)
    require(verify(SERVICE_ROOT) == entry_sha, "The installed local setup owner differs from its exact archive.")
    verify_dashboard_bootstrap = packager["verify_released_dashboard_bootstrap_payload"]
    verify_dashboard_bootstrap(archived_root)
    verify_dashboard_bootstrap(SERVICE_ROOT)
    verify_doctor = packager["verify_released_doctor_product_ux"]
    require(verify_doctor(SERVICE_ROOT) == verify_doctor(archived_root),
            "The installed Doctor compatibility payload differs from its exact archive.")
    for relative, cap in (("relai-service-runtime.json", 4 * 1024 * 1024),
                          (packager["LOCAL_SETUP_HTTP_ENTRY"], 32 * 1024), ("node-runtime/node", 256 * 1024 * 1024)):
        installed, archived = SERVICE_ROOT / relative, archived_root / relative
        local, original = installed.lstat(), archived.lstat()
        require(stat.S_ISREG(local.st_mode) and local.st_uid == 0 and local.st_nlink == 1
                and not local.st_mode & 0o022 and installed.resolve(strict=True) == installed
                and stat.S_ISREG(original.st_mode) and archived.resolve(strict=True) == archived
                and 0 < local.st_size == original.st_size <= cap and digest(installed) == digest(archived),
                "The refusal fixture must execute the exact installed Debian Node and HTTP entry.")

    def profile_stamp():
        members = [home, *sorted(home.rglob("*"))]
        require(len(members) <= 16, "The retired setup proof has an unexpected profile inventory.")
        return {str(item.relative_to(home)): (st.st_dev, st.st_ino, st.st_mode, st.st_size,
                                            st.st_mtime_ns, st.st_ctime_ns)
                for item in members for st in [item.lstat()]}

    env = {"HOME": str(home), "TMPDIR": str(home), "PATH": "/usr/bin:/bin", "LC_ALL": "C",
           "REL_AI_MCP_CONFIG": str(state / "config.json"), "REL_AI_MCP_STATE_DIR": str(state)}
    before = profile_stamp()
    for flag in ("--initialize-local", "--fresh-work-writer"):
        attempt = subprocess.run([SERVICE_NODE, SERVICE_ENTRY, flag], cwd=home, env=env,
                                 stdin=subprocess.DEVNULL, capture_output=True, timeout=8, check=False)
        expected = f"error: unknown option '{flag}'".encode("ascii")
        require(attempt.returncode == 1 and not attempt.stdout and len(attempt.stderr) < 16 * 1024
                and attempt.stderr.splitlines()[:1] == [expected] and not os.path.lexists(state)
                and profile_stamp() == before,
                "The installed HTTP entry accepted a retired setup flag or changed its throwaway profile.")
        require_service_port_closed()
    publisher = prove_retired_node_connector_publisher(home, packager["verify_released_connector_publish_payload"], archived_root)
    return entry_sha, publisher["src/httpServer.ts"], publisher["src/connectionProfile.js"]


def prove_pristine_setup(home, env, *, archive_extract=None, archive=None):
    # Same packaged executable and private display. No pre-seeded config/token,
    # IPC injection, stock launcher, synthetic bridge, or process signals on success.
    home.mkdir(mode=0o700)
    env = dict(env, HOME=str(home))
    for key in ("RUNTIME", "CONFIG", "DATA", "STATE", "CACHE"):
        leaf = home / key.lower()
        leaf.mkdir(mode=0o700)
        env[f"XDG_{key}_DIR" if key == "RUNTIME" else f"XDG_{key}_HOME"] = str(leaf)

    state = home / ".rel-ai-mcp"
    config, secret_file, profile = [state / name for name in ("config.json", ".env", "connection.json")]
    require((archive_extract is not None) == (archive is not None) == RELEASE_INPUT,
            "Pristine local setup archive comparison belongs only to the ordinary release.")
    entry_sha, http_sha, profile_sha = (prove_retired_node_local_setup(home, archive_extract)
                                      if RELEASE_INPUT else (None, None, None))
    require_service_port_closed()
    command = supervisor_command()
    with subprocess.Popen(command, env=env, cwd=home, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE) as supervisor:
        pidfd = None
        try:
            require(select.select([supervisor.stdout], [], [], 5)[0],
                    "The pristine desktop did not report its process identity.")
            start = json.loads(supervisor.stdout.readline(256))
            pid = start["pid"]
            pidfd = os.pidfd_open(pid)
            require(process_identity(pid) == (supervisor.pid, start["start_ticks"]),
                    "The pristine desktop process did not match the test supervisor.")
            button = wait_for_accessible_control(pid, pidfd, "Start local service", 35)

            require(not any(os.path.lexists(path) for path in (config, secret_file, profile)),
                    "The pristine app wrote local setup files without a click.")
            require_service_port_closed()
            click_accessible_control(button)
            deadline = time.monotonic() + 20
            while not profile.is_file():
                require(app_is_alive(pidfd) and time.monotonic() < deadline,
                        "Local setup did not publish a connector profile after the click.")
                time.sleep(0.1)
            for path in (config, secret_file, profile):
                require(path.is_file() and not path.is_symlink() and path.stat().st_mode & 0o777 == 0o600,
                        "Local setup did not create private regular files.")
            record = json.loads(profile.read_text())
            require(record.get("host") == LOOPBACK and record.get("port") == SERVICE_PORT
                    and not record.get("tunnelId") and record.get("configPath") == str(config),
                    "Local setup published a different connection than the owned loopback service.")
            credentials = secret_file.read_text()
            match = re.search(r'^REL_AI_MCP_TOKEN="?([A-Za-z0-9_-]{43})"?$', credentials, re.M)
            require(match is not None and "REL_AI_MCP_LOCAL_ONLY=1" in credentials.splitlines(),
                    "Local setup did not save a private bearer and local-only configuration.")
            prove_owned_http_service(pid, match[1])
            wait_for_ui(pid, pidfd, {"Running: The native owner verified the local connection service."}, timeout=8)
            require(find_accessible_control(pid, "Start local service") is None,
                    "The installed dashboard still offered first-run setup while running.")

            # The same installed dashboard must also manage a saved connection,
            # not try the pristine initializer again or replace any setup file.
            saved = {path: digest(path) for path in (config, secret_file, profile)}
            click_accessible_control(wait_for_accessible_control(pid, pidfd, "Stop local service", 8))
            wait_for_ui(pid, pidfd, {"Stopped: The local connection service is stopped."}, timeout=15)
            require_service_port_closed()
            click_accessible_control(wait_for_accessible_control(pid, pidfd, "Start local service", 8))
            wait_for_ui(pid, pidfd, {"Running: The native owner verified the local connection service."}, timeout=20)
            prove_owned_http_service(pid, match[1])
            require(saved == {path: digest(path) for path in saved},
                    "The native stop and start actions rewrote the saved local connection.")
            print("RELAI_INSTALLED_DEB_SAVED_SERVICE=explicit-stop explicit-start unchanged-profile authorized-mcp-discover", flush=True)

            windows = managed_windows(env)
            require(len(windows) == 1 and windows[0][1] == pid,
                    "Expected one pristine installed desktop window.")
            requested_at = request_normal_close(pid, pidfd, env, windows[0][0])
            require(supervisor.wait(timeout=CLOSE_TIMEOUT_S + DRAIN_TIMEOUT_S + 1) == 0,
                    "The pristine installed desktop did not drain its owned children.")
            receipt = read_supervisor_receipt(supervisor.stdout)
            require(receipt["code"] == 0 and 0 <= receipt["exited_at"] - requested_at <= CLOSE_TIMEOUT_S,
                    "The pristine installed executable did not exit normally.")
            require(receipt["rust_bootstraps"] == 1,
                    "The installed Debian app did not use its Rust first-run transaction exactly once.")
            require_service_port_closed()
            print("RELAI_INSTALLED_DEB_FIRST_RUN=explicit-click rust-bootstrap private-profile "
                  "authorized-mcp-discover exit0 port-released", flush=True)
            if entry_sha is not None:
                archive_sha = digest(archive)
                print(f"RELAI_INSTALLED_DEB_LOCAL_SETUP_OWNER=fresh archive={archive_sha} cli={entry_sha} "
                      "retired-node-flags-refused no-state-writes rust-bootstrap=1 authenticated-drained", flush=True)
                print(f"RELAI_INSTALLED_DEB_CONNECTOR_PUBLISH=fresh archive={archive_sha} "
                      f"http={http_sha} profile={profile_sha} "
                      "rust-first-write alternate-port-no-node-publish saved-restart-unchanged", flush=True)
        finally:
            if pidfd is not None:
                os.close(pidfd)
            terminate(supervisor)


# The clean-runtime container stages this script alone. Share the failure
# cleanup here; the in-repo upgrade harness already loads this observer.
def cleanup_step(label, callback, *args):
    # Cleanup failure is fatal on success. On failure, report it separately
    # without replacing the actual failed assertion (or logging profile data).
    failing = sys.exc_info()[1] is not None
    try:
        callback(*args)
    except Exception as secondary:
        if not failing:
            raise
        detail = type(secondary).__name__
        if isinstance(secondary, OSError):
            detail += f" errno={secondary.errno}"
        print(f"Additional DEB proof cleanup failure ({label}): {detail}", file=sys.stderr)


def drain_failed_desktop(supervisor, pid, pidfd, env, closing):
    """Failure only: keep the original subreaper and Openbox until app exit."""
    # The caller verified the installed executable, parent and start ticks
    # after opening this pidfd. Never target a window or PID by name alone.
    if not closing and app_is_alive(pidfd):
        try:
            windows = managed_windows(env)
            require(len(windows) == 1 and windows[0][1] == pid, "No owned installed desktop window available.")
            request_normal_close(pid, pidfd, env, windows[0][0])
            closing = True
        except (RuntimeError, OSError, subprocess.SubprocessError):
            # There may not yet be a window. Only the already failed proof
            # can reach this path; no termination can satisfy a close gate.
            closing = False
    if app_is_alive(pidfd) and (
            not closing or not select.select([pidfd], [], [], CLOSE_TIMEOUT_S)[0]):
        try:
            signal.pidfd_send_signal(pidfd, signal.SIGTERM)
        except ProcessLookupError:
            pass
    require(supervisor.wait(timeout=DRAIN_TIMEOUT_S + 1) == 0
            and not app_is_alive(pidfd), "Failed installed proof did not drain its owned desktop.")


def unjoined_work_status_dispatch(receipt, prior_status_pids):
    # These are the existing decoded private frames; use only the Status
    # subsequence. One extra frame diagnoses an unjoined dispatch, not its
    # HTTP correlation, pinned executable hash, or a verified request.
    frames = receipt.get("read_frames")
    if frames is None:
        return "unavailable"
    pids = tuple(pid for pid, method, _, binding in frames
                 if method == "tools/call" and binding == "relai_work:status")
    matched = len(prior_status_pids)
    if len(set(pids)) != len(pids) or pids[:matched] != prior_status_pids:
        return "ambiguous"
    remaining = len(pids) - matched
    return {0: "none", 1: "unjoined-one"}.get(remaining, "ambiguous")


def drain_failed_fresh_proof(supervisor, pid, pidfd, env, closing, error):
    cleanup, dispatch = "unconfirmed", "unavailable"
    try:
        # Keep the app, window manager and private log under the original
        # supervisor until the same bounded owned-process drain completes.
        drain_failed_desktop(supervisor, pid, pidfd, env, closing)
        require_service_port_closed()
        cleanup = "drained"
        if isinstance(error, MissingWorkStatusChild):
            receipt = read_supervisor_receipt(supervisor.stdout)
            dispatch = unjoined_work_status_dispatch(receipt, error.prior_pids)
    finally:
        if isinstance(error, MissingWorkStatusChild):
            print(f"RELAI_INSTALLED_DEB_WORK_STATUS_WITNESS_MISS=probe={error.probe} "
                  f"dispatch={dispatch} cleanup={cleanup}", file=sys.stderr, flush=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("expected_sha256", help="sha256 of the pure production Rust executable")
    cli.add_argument("--release-input", action="store_true", help="verify the historical Debian package identity")
    cli.add_argument("--archive", type=Path, help="exact DEB paired with --archive-extract")
    cli.add_argument("--archive-extract", type=Path, help="already verified release DEB extraction for comparison only")
    cli.add_argument("--withheld-read-proof", action="store_true", help="CI-only private-namespace owner-loss proof")
    cli.add_argument("--withheld-observer-origin", help=argparse.SUPPRESS)
    args = cli.parse_args()
    if (args.withheld_read_proof and not args.release_input) or (args.withheld_observer_origin and not args.withheld_read_proof):
        cli.error("withheld proof requires the explicit release-input observer")
    if (args.archive_extract is not None) != args.release_input or (args.archive is not None) != args.release_input:
        cli.error("--archive-extract and --archive must be paired with --release-input")
    require_disposable_ci()
    if args.withheld_read_proof:
        if args.withheld_observer_origin is None:
            return isolate_deb_observer(__file__, sys.argv[1:])
        enable_withheld_observer(args.withheld_observer_origin)
    if args.release_input:
        use_release_input_layout()
    require(re.fullmatch(r"[0-9a-f]{64}", args.expected_sha256), "Expected an exact binary SHA-256.")
    installed = subprocess.check_output(
        ["dpkg-query", "-W", "-f=${db:Status-Status}", PACKAGE], text=True
    )
    require(installed == "installed", "No installed Rust Debian candidate.")
    require(f"Exec={BINARY}" in LAUNCHER.read_text().splitlines(), "Installed desktop entry points elsewhere.")
    require(digest(BINARY) == args.expected_sha256, "Installed executable differs from the production build.")
    # Only the outside observer needs the accessibility library or bus.
    global Atspi, GLib
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi, GLib

    with ExitStack() as cleanup:
        temporary = tempfile.TemporaryDirectory(prefix="relai-ci-installed-")
        cleanup.callback(cleanup_step, "profile", temporary.cleanup)
        home = Path(temporary.name).resolve()
        config_dir = home / ".rel-ai-mcp"
        config_dir.mkdir(mode=0o700)
        project = home / "isolated-project"
        project.mkdir(mode=0o700)
        for leaf in ("run", "config", "data", "state", "cache"):
            (home / leaf).mkdir(mode=0o700)
        config = config_dir / "config.json"
        fixture = json.dumps({"version": 7, "workspaces": {PROJECT_ALIAS: {"path": str(project)}},
                              "projectAccess": {"directFilesystem": True}})
        config.write_text(fixture)
        config.chmod(0o600)
        token = secrets.token_hex(32)
        launch_env = config_dir / ".env"
        launch_env.write_text(f"REL_AI_MCP_TOKEN={token}\n")
        launch_env.chmod(0o600)
        launch_env_sha = digest(launch_env)

        env = {k: v for k, v in os.environ.items() if not k.startswith(("REL_AI_", "NODE_"))}
        env.update(HOME=str(home), XDG_RUNTIME_DIR=str(home / "run"),
                   XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"),
                   XDG_STATE_HOME=str(home / "state"), XDG_CACHE_HOME=str(home / "cache"),
                   GTK_A11Y="1", NO_AT_BRIDGE="0", GDK_BACKEND="x11", LC_ALL="C.UTF-8")
        if args.release_input:
            install_disposable_browser_xauthority(home, env)
        folder_receipt = prepare_directory_handler(home, env)
        Atspi.set_timeout(1500, 15000)
        require(Atspi.init() in (0, 1), "Could not connect to the private accessibility bus.")
        # GTK/WebKit can honor the bus's accessibility switch; enable it only
        # on this throwaway session instead of modifying desktop preferences.
        subprocess.run([
            "gdbus", "call", "--session", "--dest", "org.a11y.Bus", "--object-path",
            "/org/a11y/bus", "--method", "org.freedesktop.DBus.Properties.Set",
            "org.a11y.Status", "IsEnabled", "<true>",
        ], check=True, env=env, timeout=5, stdout=subprocess.DEVNULL)
        with tempfile.TemporaryFile() as log:
            wm = subprocess.Popen(["openbox"], env=env, stdout=log, stderr=log, cwd=home)
            try:
                wait_for_deb_openbox(wm, env)
                require_service_port_closed()
                with subprocess.Popen(
                    supervisor_command(),
                    env={**env, "REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH": "1"} if args.release_input else env,
                    stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=None,
                    cwd=home,
                ) as supervisor:
                    pidfd, verified_pid, closing = None, None, False
                    try:
                        require(select.select([supervisor.stdout], [], [], 5)[0],
                                "The test supervisor did not start the installed executable.")
                        start = json.loads(supervisor.stdout.readline(256))
                        pid, start_ticks = start["pid"], start["start_ticks"]
                        require(type(pid) is int and pid > 0 and type(start_ticks) is int and start_ticks > 0,
                                "The test supervisor did not report the installed process identity.")
                        pidfd = os.pidfd_open(pid)
                        require(process_identity(pid) == (supervisor.pid, start_ticks) and app_is_alive(pidfd),
                                "The installed process identity changed before observation.")
                        require(Path(f"/proc/{pid}/exe").resolve(strict=True) == BINARY.resolve(strict=True),
                                "The installed desktop executable changed before observation.")
                        verified_pid = pid
                        wait_for_ui(pid, pidfd)
                        service_pid = prove_owned_http_service(pid, token)
                        read_owner = selected_deb_read_owner(home, args.archive_extract)
                        if args.release_input:
                            require(read_owner is not None, "The ordinary DEB must select canonical Rust Read.")
                            observations, uri_work = prove_selected_deb_read(service_pid, token, project, read_owner, config_dir)
                        prove_project_folder(pid, pidfd, project, folder_receipt)
                        restored = prove_duplicate_activation(pid, pidfd, env, home)
                        wait_for_ui(pid, pidfd)
                        print("RELAI_INSTALLED_DEB_DUPLICATE=exit0 same-window focused no-second-profile", flush=True)
                        if args.release_input:
                            prove_native_git_status(pid, pidfd)
                        requested_at = request_normal_close(pid, pidfd, env, restored)
                        closing = True
                        result = supervisor.wait(timeout=CLOSE_TIMEOUT_S + DRAIN_TIMEOUT_S + 1)
                        require(result == 0, "Owned process drain failed; see its bounded diagnostic.")
                        receipt = read_supervisor_receipt(supervisor.stdout)
                        require(receipt["code"] == 0 and
                                0 <= receipt["exited_at"] - requested_at <= CLOSE_TIMEOUT_S,
                                "The installed executable did not exit normally after the X11 close.")
                        require_service_port_closed()
                        require(receipt["rust_bootstraps"] == 0,
                                "A saved Debian launch unexpectedly ran the Rust bootstrap.")
                        require(not (config_dir / "connection.json").exists(),
                                "The proof unexpectedly changed the saved connector profile.")
                        if args.release_input:
                            report_installed_read(observations, receipt, read_owner, args.archive, "fresh")
                        print("RELAI_INSTALLED_DEB_NATIVE_SERVICE_DRAIN=port-released", flush=True)
                        print("RELAI_INSTALLED_DEB_OWNED_DRAIN="
                              f"{receipt['drain_ms']}ms reaped={receipt['reaped']}")
                    except Exception as error:
                        if verified_pid is not None and supervisor.poll() is None:
                            cleanup_step("desktop drain", drain_failed_fresh_proof, supervisor,
                                         verified_pid, pidfd, env, closing, error)
                        raise
                    finally:
                        if pidfd is not None:
                            cleanup_step("pidfd", os.close, pidfd)
                        cleanup_step("supervisor", terminate, supervisor)
                if args.release_input:
                    prove_installed_desktop_open_uri(home, env, token, read_owner, args.archive, "fresh", uri_work)
                    prove_installed_desktop_reveal(home, env, project, config_dir, token, read_owner, args.archive, "fresh", uri_work)
                    prove_installed_desktop_open_path(home, env, token, read_owner, args.archive, "fresh", uri_work)
                    prove_installed_desktop_application(home, env, token, read_owner, args.archive, "fresh", uri_work)
                    prove_installed_workspace_queue(home, env, project, token, read_owner, args.archive_extract, args.archive, "fresh")
                prove_pristine_setup(home / 'pristine', env, archive_extract=args.archive_extract, archive=args.archive)
            finally:
                cleanup_step("window manager", terminate, wm)
        require(config.read_text() == fixture and digest(launch_env) == launch_env_sha
                and not os.path.lexists(config_dir / "connection.json"),
                "The installed app changed the separately seeded profile during the pristine setup proof.")
    Atspi.exit()
    print("RELAI_INSTALLED_DEB_NATIVE_UI=healthy projects=1 exit=0")
    if args.release_input:
        print("RELAI_INSTALLED_RELEASE_INPUT=native package=rel-ai-mcp-launcher upgrade=unverified")


if __name__ == "__main__":
    if sys.argv[1:] in (["--supervise-owned-desktop"], ["--supervise-owned-desktop", "--release-input"]):
        if len(sys.argv) == 3:
            use_release_input_layout()
        supervise_owned_desktop()
    else:
        sys.exit(main() or 0)
