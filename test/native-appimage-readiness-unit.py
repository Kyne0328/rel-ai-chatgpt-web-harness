#!/usr/bin/env python3
"""Exercise the AppImage smoke diagnostics and private release-input contract."""
from contextlib import redirect_stdout
import copy
import hashlib
import json
import os
import runpy
import select
import signal
import sys
import tempfile
from types import SimpleNamespace
from unittest.mock import patch
from io import BytesIO, StringIO
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]
smoke = runpy.run_path(str(ROOT / "scripts/smoke-native-appimage-linux.py"))
wait_for_ewmh = smoke["wait_for_ewmh"]
managed_windows_when_ready = smoke["managed_windows_when_ready"]
app_exit_diagnostic = smoke["app_exit_diagnostic"]


class LateClientList:
    def __init__(self):
        self.client_attempts = 0

    def __call__(self, command, **kwargs):
        if command[1] == "-m":
            return subprocess.CompletedProcess(command, 0, "Name: Openbox\n", "")
        self.client_attempts += 1
        if self.client_attempts == 1:
            return subprocess.CompletedProcess(
                command, 1, "", "Cannot get client list properties.\n(_NET_CLIENT_LIST or _WIN_CLIENT_LIST)\n"
            )
        return subprocess.CompletedProcess(command, 0, "", "")


late = LateClientList()
assert wait_for_ewmh({}, run=late, sleep=lambda _delay: None, timeout=0.5) == []
assert late.client_attempts == 2


def fatal(command, **kwargs):
    if command[1] == "-m":
        return subprocess.CompletedProcess(command, 0, "Name: Openbox\n", "")
    return subprocess.CompletedProcess(command, 2, "", "Cannot open display.\n")


try:
    managed_windows_when_ready({}, run=fatal)
except RuntimeError as error:
    assert "Cannot open display." in str(error)
else:
    raise AssertionError("fatal wmctrl failures must not be treated as late EWMH readiness")


opaque = b'opaque-child-line'
quoted_secret = b'{"token":"fixture-secret","message":"opaque-child-line"}'
encoded_secret = b"encoded=Zml4dHVyZS1zZWNyZXQ="
diagnostic = app_exit_diagnostic(
    BytesIO(
        b"WebKitWebProcess: cannot open display :99\n"
        + quoted_secret + b"\n"
        + opaque + b"\n"
        + encoded_secret + b"\n"
    ),
    phase="mounted GUI startup",
    returncode=1,
)
assert "phase=mounted GUI startup" in diagnostic
assert "exit=1" in diagnostic
assert "category=WebKit/display" in diagnostic
assert "scanned_bytes=146" in diagnostic
assert "truncated=false" in diagnostic
for secret in (b"fixture-secret", b"opaque-child-line", b"Zml4dHVyZS1zZWNyZXQ="):
    assert secret.decode() not in diagnostic

large = BytesIO(b"known safe WebKit failure\n" + b"quoted-token=fixture-secret\n" + b"x" * 20000)
truncated = app_exit_diagnostic(large, phase="mounted GUI startup", returncode=-6)
assert "category=WebKit/display" in truncated
assert "signal=6" in truncated
assert "scanned_bytes=16384" in truncated
assert "truncated=true" in truncated
assert "fixture-secret" not in truncated

for payload, expected in (
    (b"No suitable fusermount binary found on the $PATH\nexecv error: no entry", "FUSE helper"),
    (b"fuse: failed to open /dev/fuse: Operation not permitted\n", "FUSE device access"),
    (b"fusermount3: mount failed: Operation not permitted\n", "FUSE mount permission"),
    (b"fuse: mount failed: Invalid argument\n", "FUSE mount argument"),
    (b"Cannot mount AppImage, please check your FUSE setup.\nexecv error: no entry", "FUSE mount"),
    (b"execv error: no entry", "AppRun exec"),
    (b"opaque standalone failure", "unknown startup failure"),
):
    result = app_exit_diagnostic(BytesIO(payload), phase="mounted GUI startup", returncode=127)
    assert f"category={expected}," in result
    assert payload.decode() not in result

print("Native AppImage late-EWMH readiness passed.")


def refused(expected, action):
    try:
        action()
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        assert expected in str(error), str(error)
    else:
        raise AssertionError(f"Accepted invalid candidate: {expected}")


# Failed launcher cleanup is separate from acquisition and cannot change or
# mask the preceding production-path failure. The mount parent never walks
# even an ordinary nested fixture, much less mounted read-only contents.
with tempfile.TemporaryDirectory() as scratch, patch.dict(os.environ, TMPDIR=scratch), \
        patch.object(tempfile, "tempdir", scratch):
    inside = None
    try:
        with smoke["private_mount_parent"]() as mount_parent:
            fake_mount = mount_parent / "inert"
            fake_mount.mkdir()
            inside = fake_mount / "AppRun"
            inside.write_bytes(b"inert read-only payload")
            inside.chmod(0o400)
            raise RuntimeError("the real Settings failure")
    except RuntimeError as error:
        assert str(error) == "the real Settings failure"
        assert error.__notes__ == ["The private AppImage mount directory did not empty."]
    else:
        raise AssertionError("AppImage cleanup masked the first failure")
    assert inside.read_bytes() == b"inert read-only payload"


# The failed-launch fallback signals only the already proven daemon pidfd,
# never a recycled PID/path. With no custody proof it only stops its child.
drain = smoke["drain_failed_launch"]
namespace = drain.__globals__
app = SimpleNamespace(pid=100, poll=lambda: None)
calls = []
with patch.dict(namespace["smoke"],
                request_normal_close=lambda *args: calls.append(("close", *args)),
                terminate=lambda process: calls.append(("terminate", process))), \
        patch.dict(namespace, original_mount_present=lambda mount_id, *, device: (
            mount_id == b"11" and device == 12
        ), wait_for_owned_mount_drain=lambda *args: calls.append(("drain", *args))), \
        patch.object(signal, "pidfd_send_signal", side_effect=lambda *args: calls.append(("signal", *args))):
    app.wait = lambda *, timeout: calls.append(("wait", timeout))
    departed = SimpleNamespace(poll=lambda milliseconds: [] if milliseconds == 1_000 else [(31, select.POLLIN)])
    mounted = (Path("/inert"), b"11", 12, 31, departed)
    drain(app, 22, {}, 101, mounted)
    assert calls == [("close", 100, 22, {}, 101), ("wait", 23), ("terminate", app),
                     ("signal", 31, signal.SIGTERM), ("drain", Path("/inert"), b"11", departed)]
    calls.clear()
    drain(app, 22, {}, None, None)
    assert calls == [("terminate", app)]
    calls.clear()
    departed.poll = lambda _milliseconds: [(31, select.POLLIN)]
    drain(app, 22, {}, None, mounted)
    assert calls == [("terminate", app), ("drain", Path("/inert"), b"11", departed)]


# The outside observer must click visible, PID-bound controls and insist on a
# real successful metadata result, not an unavailable/failed status or an
# offered legacy update. This unit never launches or prints a mounted proof.
proof = smoke["prove_appimage_update_check"]
calls = []
roles = SimpleNamespace(LINK="link", PUSH_BUTTON="button", CHECK_BOX="check", TOGGLE_BUTTON="toggle")


def visible_control(pid, pidfd, label, timeout, *, role=roles.PUSH_BUTTON):
    assert (pid, pidfd) == (100, 101) and timeout > 0
    assert role == (roles.PUSH_BUTTON if label == "Check for updates" else roles.LINK)
    return label


def observe_status(pid, pidfd, expected, timeout, *, match_any=False, timeout_readback=None):
    assert (pid, pidfd) == (100, 101) and timeout > 0
    if match_any:
        assert timeout == 25
        assert "Native AppImage updates are not available through this channel." in expected
        assert any("has not been verified" in state for state in expected)
        assert not set(timeout_readback) & expected
        assert set(timeout_readback.values()) == {"idle", "checking", "unavailable"}
        assert calls[-1] == "Check for updates"
    else:
        assert timeout_readback is None
        assert calls == ["Settings", "Application"]


with patch.dict(proof.__globals__["smoke"], wait_for_accessible_control=visible_control,
                wait_for_ui=observe_status, click_accessible_control=lambda control: calls.append(control),
                find_accessible_control=lambda _pid, _label, _role, *, prefix: None if prefix else "bad selector"):
    proof(100, 101, SimpleNamespace(Role=roles), None)
    assert calls == ["Settings", "Application", "Check for updates"]
    calls.clear()
    with patch.dict(proof.__globals__["smoke"], find_accessible_control=lambda _pid, label, _role, *, prefix: (
        "bad control" if prefix and "Install update".startswith(label) else None
    )):
        refused("exposed a download or install control", lambda: proof(100, 101, SimpleNamespace(Role=roles), None))

# A native lookup result only annotates an already failed UI observation.
# No log read can change a success, write position or the original exception.
prefix = b"RELAI_APPIMAGE_LISTING="
marker = prefix + b"http-403\n"
limit = smoke["APP_LOG_LIMIT"]
exact = b"\n" * (limit - len(marker)) + marker
for data, expected in (
    (quoted_secret + b"\n" + marker, "http-403"),
    (exact, "http-403"), (exact + b"x", "not-observed"),
    (marker[:-1], "not-observed"), (marker + marker, "not-observed"),
    (marker + prefix + b"bad", "not-observed"), (b"quoted " + marker, "not-observed"),
    (prefix + b"transport-io\r\n", "not-observed"), (prefix + quoted_secret + b"\n", "not-observed"),
):
    with tempfile.TemporaryFile() as log:
        log.write(data)
        log.flush()
        assert smoke["listing_readback"](log) == expected and log.tell() == len(data)
    assert smoke["listing_readback"](log) == "not-observed"  # closed file must not mask the UI failure


def failed_delivery(*args, **kwargs):
    if kwargs.get("match_any"):
        raise RuntimeError("unchanged UI failure")


with patch.dict(proof.__globals__["smoke"], wait_for_accessible_control=visible_control,
                wait_for_ui=failed_delivery, click_accessible_control=lambda _: None), tempfile.TemporaryFile() as log:
    log.write(quoted_secret + b"\n" + prefix + b"checked\n")
    log.flush()
    try:
        proof(100, 101, SimpleNamespace(Role=roles), log)
    except RuntimeError as error:
        assert str(error) == "unchanged UI failure"
        assert error.__notes__ == ["Mounted Settings native lookup: checked."]
    else:
        raise AssertionError("A successful metadata check cannot replace the mounted UI result.")


# Exercise the actual wait logic. Failure readback comes from the same PID's
# bounded snapshots and cannot satisfy the terminal success predicate.
ui_wait = proof.__globals__["smoke"]["wait_for_ui"]
ui = ui_wait.__globals__
owned_app = SimpleNamespace(get_process_id=lambda: 100)
other_app = SimpleNamespace(get_process_id=lambda: 200)
readback = {"Idle label": "idle", "Pending label": "checking", "Failed label": "unavailable"}
success = "Accepted label"


def ui_wait_case(owned_text, expected_state):
    nodes = [other_app] if owned_text is None else [other_app, owned_app]
    desktop = SimpleNamespace(get_child_count=lambda: len(nodes), get_child_at_index=nodes.__getitem__)
    ticks = iter(range(8))
    with patch.dict(ui, app_is_alive=lambda fd: fd == 101,
                    Atspi=SimpleNamespace(get_desktop=lambda _: desktop),
                    time=SimpleNamespace(monotonic=lambda: next(ticks), sleep=lambda _: None),
                    visible_texts=lambda node, allowed, **_options: (
                        {success} if node is other_app else owned_text & allowed
                    )):
        try:
            ui_wait(100, 101, {success}, 3, match_any=True, timeout_readback=readback)
        except RuntimeError as error:
            assert expected_state is not None
            assert str(error) == "The installed WebView did not show the expected native dashboard state."
            assert error.__notes__ == [f"Last mounted Settings readback: {expected_state}."]
        else:
            assert expected_state is None


ui_wait_case({success}, None)
ui_wait_case({"Idle label"}, "idle")
ui_wait_case({"Pending label"}, "checking")
ui_wait_case({"Failed label"}, "unavailable")
ui_wait_case({"Idle label", "Failed label"}, "ambiguous")
ui_wait_case({"opaque fixture text never to be logged"}, "unclassified")
ui_wait_case(None, "not-observed")


# Differential control: the original success set is complete before a
# later volatile node. Asking for timeout-only text must not reach it.
class StaleAccessible(Exception):
    pass


def volatile_states():
    raise StaleAccessible()


def accessible(name, children=()):
    return SimpleNamespace(
        get_process_id=lambda: 100, get_name=lambda: name,
        get_state_set=lambda: SimpleNamespace(contains=lambda _: True),
        get_text_iface=lambda: None, get_child_count=lambda: len(children),
        get_child_at_index=children.__getitem__,
    )


volatile = SimpleNamespace(get_state_set=volatile_states)
tree = accessible("Idle label", (volatile, accessible(success)))
screen = SimpleNamespace(get_child_count=lambda: 1, get_child_at_index=lambda _: tree)


def unexpected_retry(_delay):
    raise AssertionError("a complete success snapshot must not be retried")


with patch.dict(ui,
                app_is_alive=lambda fd: fd == 101,
                Atspi=SimpleNamespace(get_desktop=lambda _: screen,
                                      StateType=SimpleNamespace(VISIBLE=1, SHOWING=2)),
                GLib=SimpleNamespace(Error=StaleAccessible),
                time=SimpleNamespace(monotonic=lambda: 0, sleep=unexpected_retry)):
    assert ui["visible_texts"](tree, {success}) == {success}
    try:
        ui["visible_texts"](tree, {success} | readback.keys())
    except StaleAccessible:
        pass
    else:
        raise AssertionError("the union without its old stop boundary missed the volatile control")
    ui_wait(100, 101, {success}, 3, match_any=True)
    ui_wait(100, 101, {success}, 3, match_any=True, timeout_readback=readback)


def release_input_fixture(runtime_path, feed_owner):
    # The Type 2 prefix is the real pinned release input and the packager
    # writes/independently extracts real SquashFS. The fixture binaries are
    # inert data. Only the UI launch is replaced; never run this fixture.
    packager = runpy.run_path(str(ROOT / "scripts/package-native-desktop-appimage.py"))
    version = json.loads((ROOT / "release-manifest.json").read_bytes())["applicationVersion"]
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    repo, workflow, ref = (smoke[key] for key in ("REPO", "WORKFLOW", "REF"))
    producer_env = {"GITHUB_REPOSITORY": repo, "GITHUB_WORKFLOW_REF": f"{repo}/{workflow}@{ref}",
                    "GITHUB_REF": ref, "GITHUB_SHA": commit, "GITHUB_WORKFLOW_SHA": commit,
                    "GITHUB_JOB": "mounted-appimage", "GITHUB_EVENT_NAME": "push"}
    for key in producer_env:
        refused("exact checked-out native mounted workflow",
                lambda: smoke["candidate_producer"]({**producer_env, key: "foreign"}, commit))
    basename = f"Rel.AI-MCP-{version}-linux-x64.AppImage"
    sha256 = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory(prefix="native-appimage-receipt-fixture-") as temp:
        work = Path(temp).resolve()
        stage = work / "AppDir"
        resources = {
            "AppRun": packager["APP_RUN"].encode(),
            smoke["DESKTOP_PATH"]: b"inert native relai-desktop",
            smoke["MCP_PATH"]: b"inert canonical relai-mcp",
            "com.relai.mcp.desktop": b"[Desktop Entry]\nName=Inert test desktop\n",
        }
        for entry, data in resources.items():
            target = stage / entry
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            target.chmod(0o755 if entry in ("AppRun", smoke["DESKTOP_PATH"], smoke["MCP_PATH"]) else 0o644)
        image = work / basename

        def run(*command):
            subprocess.run(command, check=True, capture_output=True, timeout=30)

        runtime = packager["runtime_header"](runtime_path)
        packager["write_image"](stage, image, runtime, work, run, sha256, epoch="0")
        archive_sha = sha256(image)
        desktop, mcp = (sha256(stage / smoke[key]) for key in ("DESKTOP_PATH", "MCP_PATH"))
        run(feed_owner, work, version)
        feed = work / "latest-linux.yml"
        feed_bytes = feed.read_bytes()
        receipt = work / smoke["CANDIDATE_RECEIPT"]
        verified_mounts = []
        reject_variant = None

        def mounted(path, desktop_sha, mcp_sha, *, substitute=None, check_updates=False):
            assert check_updates == (path.name == basename)
            assert (desktop_sha, mcp_sha, sha256(path)) == (desktop, mcp, archive_sha)
            if substitute is not None:
                assert path.name == "stale-slot.AppImage" and path.parent == substitute.parent
                assert not path.samefile(substitute) and sha256(substitute) == archive_sha
            else:
                assert path.name in (basename, "my-desktop.AppImage")
            verified_mounts.append(path.name)
            if reject_variant == path.name:
                raise RuntimeError("inert mount refused")

        execute = smoke["verify_release_input"]
        expect = lambda: execute(image, archive_sha, desktop, mcp, str(feed_owner))
        namespace = execute.__globals__
        # A simulated window cannot emit a production smoke/receipt marker
        # into the real workflow's log. Only the later live mounted run can.
        with redirect_stdout(StringIO()), patch.dict(os.environ, producer_env), \
                patch.dict(namespace, verify=mounted), patch.dict(namespace["smoke"], require_disposable_ci=lambda: None):
            # Changing descriptor content/version/arch or adding a second
            # artifact must fail in the real Rust checker before any launch.
            for tampered in (
                feed_bytes.replace(b"sha512: ", b"sha512: X", 1),
                feed_bytes.replace(b"size: ", b"size: 9", 1),
                feed_bytes.replace(b"linux-x64", b"linux-arm64"),
                b"version: 0.0.0\n" + feed_bytes.split(b"\n", 1)[1],
                feed_bytes.replace(b"releaseDate:", b"unknown: true\nreleaseDate:"),
                feed_bytes + b"unexpected second document\n",
            ):
                feed.write_bytes(tampered)
                refused("returned non-zero exit status", expect)
                assert not verified_mounts and not receipt.exists()
            feed.write_bytes(feed_bytes)
            raw = image.read_bytes()
            # Stock-shaped Type 2 same-name data with a different runtime,
            # while recomputing the outer hash, cannot acquire a native role.
            for byte in (100, 18):
                counterfeit = bytearray(raw)
                counterfeit[byte] ^= 1
                image.write_bytes(counterfeit)
                refused("not the pinned native Linux x64 AppImage",
                        lambda: execute(image, sha256(image), desktop, mcp, str(feed_owner)))
                assert not verified_mounts and not receipt.exists()
            image.write_bytes(raw)
            refused("not the exact measured packager output",
                    lambda: execute(image, "0" * 64, desktop, mcp, str(feed_owner)))
            for reject_variant in (basename, "my-desktop.AppImage", "stale-slot.AppImage"):
                refused("inert mount refused", expect)
                assert verified_mounts[-1] == reject_variant and not receipt.exists()
            reject_variant = None
            verified_mounts.clear()
            expect()
            assert verified_mounts == [basename, "my-desktop.AppImage", "stale-slot.AppImage"]

        observed = json.loads(receipt.read_bytes())
        assert observed["producer"] == smoke["candidate_producer"](producer_env, commit)
        assert observed["authorization"] == "none" and observed["version"] == version
        assert observed["archive"]["sha256"] == archive_sha and observed["feed"]["sha256"] == sha256(feed)
        check = smoke["verify_candidate_record"]
        check(receipt, observed)
        for keys, value in (
            (("authorization",), "trusted"),
            (("kind",), "installed-release-input"),
            (("platform",), "win32"),
            (("arch",), "arm64"),
            (("version",), "0.0.0"),
            (("producer", "commit"), "0" * 40),
            (("producer", "workflow"), ".github/workflows/release.yml"),
            (("archive", "sha256"), "0" * 64),
            (("feed", "sha256"), "0" * 64),
            (("mountedAndClosed",), observed["mountedAndClosed"][:1]),
        ):
            forged = copy.deepcopy(observed)
            target = forged if len(keys) == 1 else forged[keys[0]]
            target[keys[-1]] = value
            receipt.write_bytes(smoke["candidate_receipt_bytes"](forged))
            refused("differs from this job", lambda: check(receipt, observed))
        print("Inert native AppImage candidate release-input checks passed (no FUSE launch).")


if len(sys.argv) == 3:
    release_input_fixture(Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve(strict=True))
elif len(sys.argv) != 1:
    raise SystemExit("Usage: native-appimage-readiness-unit.py [PINNED_RUNTIME FEED_OWNER]")
