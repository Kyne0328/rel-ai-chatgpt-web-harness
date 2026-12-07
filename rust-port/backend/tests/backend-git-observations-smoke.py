#!/usr/bin/env python3
"""Verify one owner-bound Git metadata source through both native dashboard consumers."""
import argparse
import hashlib
import http.client
from http.cookies import SimpleCookie
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time
from urllib.parse import quote

TIMEOUT = 12
MAX_REPLY = 2 * 1024 * 1024


def check(value, detail):
    if not value:
        raise ValueError(detail)


def sha(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def inspect_tree(paths):
    found = {}
    for root in paths:
        for item in [root, *sorted(root.rglob("*"))] if root.is_dir() else [root]:
            stat = item.lstat()
            found[str(item)] = (stat.st_ino, stat.st_mode, stat.st_mtime_ns,
                                sha(item) if item.is_file() else None)
    return found


def fixture(root, branch, redirected=False):
    git = root / ".git"
    (git / "objects" / "info").mkdir(parents=True, mode=0o700)
    (git / "refs").mkdir(mode=0o700)
    (git / "HEAD").write_text(f"ref: refs/heads/{branch}\n")
    (git / "config").write_text("[core]\nrepositoryformatversion = 0\nbare = false\nfilemode = true\n")
    if redirected:
        (git / "commondir").write_text("UNREAD_REDIRECT_CANARY\n")


def readiness(stream):
    data = bytearray()
    limit = time.monotonic() + TIMEOUT
    while b"\n" not in data:
        remain = limit - time.monotonic()
        check(remain > 0 and select.select([stream], [], [], remain)[0], "service readiness timed out")
        block = os.read(stream.fileno(), 513 - len(data))
        check(block and len(data) + len(block) <= 512, "service readiness frame exceeded bound")
        data.extend(block)
    check(data.endswith(b"\n") and data.count(b"\n") == 1, "unexpected additional readiness frames")
    frame = json.loads(data)
    check(type(frame["port"]) is int and 1 <= frame["port"] <= 65535 and isinstance(frame["bootstrap"], str),
          "service readiness fields invalid")
    return frame


def run(service, assets, expected):
    check(sha(service) == expected, "service binary digest mismatch")
    cases = {
        "ordinary-review": ("topic/canonical-diagnostics", "Passed", True),
        "redirected-layout": (None, "Unavailable", True),
        "not-a-repository": (None, "Unavailable", False),
    }
    with tempfile.TemporaryDirectory(prefix="relai-git-observations-") as dirname:
        root = Path(dirname).resolve()
        workspaces = {alias: {"path": str(root / alias)} for alias in cases}
        for alias in cases:
            (root / alias).mkdir(mode=0o700)
        fixture(root / "ordinary-review", cases["ordinary-review"][0])
        fixture(root / "redirected-layout", "NEVER_DISPLAY_REDIRECTED_BRANCH", True)
        state = root / "state"
        state.mkdir(mode=0o700)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(state), "workspaces": workspaces,
            "telemetry": {"diagnosticsEnabled": False, "usageReportingEnabled": False, "endpoint": ""},
        }) + "\n")
        config.chmod(0o600)
        env = {"PATH": "", "LC_ALL": "C.UTF-8", "REL_AI_MCP_CONFIG": str(config)}
        for name in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
            folder = root / name.lower()
            folder.mkdir(mode=0o700)
            env[name] = str(folder)
        tracked = [config, *(root / alias for alias in cases)]
        before = inspect_tree(tracked)
        with subprocess.Popen([service, "--public", assets, "--port", "0", "--managed"],
                              cwd=root, env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            try:
                ready = readiness(child.stdout)

                def get(route, cookie=None):
                    headers = {"Connection": "close", "Accept-Encoding": "identity"}
                    if cookie is not None:
                        headers["Cookie"] = cookie
                    with_http = http.client.HTTPConnection("127.0.0.1", ready["port"], timeout=TIMEOUT)
                    try:
                        with_http.request("GET", route, headers=headers)
                        response = with_http.getresponse()
                        body = response.read(MAX_REPLY + 1)
                        check(len(body) <= MAX_REPLY, "dashboard response exceeded fixture bound")
                        check(b"NEVER_DISPLAY_REDIRECTED_BRANCH" not in body and b"UNREAD_REDIRECT_CANARY" not in body,
                              "unavailable metadata left the authorized boundary")
                        return response.status, response.getheader("set-cookie"), body
                    finally:
                        with_http.close()

                projects = "/api/dashboard/v10?limit=100&requireHttpToken=0"
                diagnostic = "/api/diagnostics?workspace="
                for route in [projects, diagnostic + "ordinary-review"]:
                    check(get(route)[0] in (401, 403, 404), "unauthenticated observation succeeded")
                status, header, _ = get("/dashboard?bootstrap=" + quote(ready["bootstrap"], safe=""))
                check(status == 200 and header, "dashboard bootstrap did not yield a disposable session")
                jar = SimpleCookie()
                jar.load(header)
                check(len(jar) == 1, "unexpected dashboard session cookie")
                name, = jar.keys()
                cookie = f"{name}={jar[name].value}"
                status, _, raw = get(projects, cookie)
                check(status == 200, "authenticated Projects snapshot failed")
                dashboard = json.loads(raw)
                check(dashboard["ok"] and dashboard["processRoster"] == {
                    "status": "unavailable", "reason": "owner_not_connected",
                }, "this route unexpectedly claims Process authority")
                observed = {}
                for alias, (branch, wanted_status, is_git) in cases.items():
                    rows = [row for row in dashboard["config"]["workspaces"] if row["alias"] == alias]
                    check(len(rows) == 1 and rows[0]["operational"]["branch"] == branch
                          and rows[0]["operational"]["isGit"] is is_git
                          and dashboard["workspaceStates"][alias]["branch"] == branch,
                          "Projects branch metadata differs from the authorized bounded observation")
                    status, _, raw = get(diagnostic + quote(alias, safe=""), cookie)
                    check(status == 200, "authenticated Troubleshooting for configured alias failed")
                    payload = json.loads(raw)
                    evidence = [row for row in payload["checks"] if row["id"] == "git-workspace"]
                    check(len(evidence) == 1 and evidence[0]["status"] == wanted_status
                          and payload["scope"]["workspace"] == alias,
                          "Troubleshooting Git layout observation changed")
                    operational = rows[0]["operational"]
                    keys = ("exists", "isGit", "branch", "unborn", "ahead", "behind", "dirty", "changedFileCount",
                            "sessionChangedFileCount", "remotes", "remoteAvailable", "mutationBlock")
                    observed[alias] = {"projectGit": {key: operational[key] for key in keys},
                                       "diagnosticCheck": evidence[0]}
                check(get(diagnostic + "not-configured", cookie)[0] == 404,
                      "a request alias granted a new project")
                check(get(diagnostic + quote(str(root / "ordinary-review"), safe=""), cookie)[0] == 400,
                      "a request path replaced the configured alias")
                check(get(diagnostic + "ordinary-review&command=unapproved", cookie)[0] == 400,
                      "an unrecognized command option was accepted")
                child.stdin.close()
                check(child.wait(timeout=TIMEOUT) == 0, "managed service exit was not clean")
                check(child.stdout.read(1) == child.stderr.read(1) == b"", "unexpected managed service output")
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=TIMEOUT)
        check(inspect_tree(tracked) == before, "owned project metadata or config changed")
    check(sha(service) == expected, "service binary changed during the smoke")
    return {
        "status": "pass", "serviceSha256": expected, "authenticatedProjects": 1, "authenticatedDiagnostics": 3,
        "unauthenticatedDenials": 2, "invalidAliasOrPathDenials": 2, "positiveBranch": "topic/canonical-diagnostics",
        "positiveWorktree": True, "redirectedAndNonGitUnavailable": 2, "processRosterUnavailable": True,
        "commandOptionDenied": True, "fixtureUnchanged": True, "cleanEof": True, "observations": observed,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path)
    parser.add_argument("--assets", required=True, type=Path)
    parser.add_argument("--sha256", required=True)
    args = parser.parse_args()
    try:
        check(sys.platform.startswith("linux"), "this smoke requires Linux descriptor observations")
        service, assets = args.service.resolve(strict=True), args.assets.resolve(strict=True)
        check(service.is_file() and assets.is_dir(), "expected executable and matched asset directory")
        print(json.dumps(run(service, assets, args.sha256), sort_keys=True))
    except (ValueError, OSError, KeyError, TypeError, subprocess.SubprocessError) as exc:
        print(f"Git observations smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
