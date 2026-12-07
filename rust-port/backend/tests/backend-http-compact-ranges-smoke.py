#!/usr/bin/env python3
"""Positive local HTTP read of compact end-only ranges across two exact grants."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import secrets
import subprocess
import tempfile

TIMEOUT = 8
BIG = "notes/long.txt"
SMALL = "notes/short.txt"
NEIGHBOR = "notes/unlisted.txt"
MARK = "Unselected synthetic row"
HINT = "Large or interpolation-heavy file — prefer relai_edit with oldText/newText over a full rewrite."
LINES = {
    BIG: ["First café 雪 🧪", "Second naïve line", *[f"{MARK} {i}" for i in range(185)]],
    SMALL: ["Overview: résumé", "Fictional leaf Ω", f"{MARK} in short file"],
}
DATA = {label: ("\r\n".join(rows) + "\r\n").encode("utf-8") for label, rows in LINES.items()}
CASES = [
    ({"paths": [SMALL, BIG], "endLine": 2}, [(SMALL, 2), (BIG, 2)]),
    ({"ranges": [{"path": BIG, "endLine": 1}, {"path": SMALL, "endLine": 2}]},
     [(BIG, 1), (SMALL, 2)]),
]


def run(service, assets, expected_sha, require_omission, helper, transport, http):
    check, digest, snapshot = helper["check"], helper["digest"], helper["snapshot"]
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    check((assets / "dashboard-generated-manifest.json").is_file(), "--assets needs the matched public graph")
    with tempfile.TemporaryDirectory(prefix="relai-http-compact-ranges-") as directory:
        root = Path(directory).resolve()
        env = transport["fixture_env"](root)
        config = Path(env["REL_AI_MCP_CONFIG"])
        project = root / "project"
        project.mkdir(mode=0o700)
        (project / "notes").mkdir(mode=0o700)
        for label, data in [*DATA.items(), (NEIGHBOR, (MARK + " in ungranted file").encode())]:
            path = project / label
            path.write_bytes(data)
            path.chmod(0o600)
        alias = http["ALIAS"]
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {alias: {"path": str(project), "repoSlug": "fixtures/http-compact-ranges"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        token = secrets.token_hex(32)
        env.update(REL_AI_MCP_TOKEN=token, REL_AI_MCP_READ_WORKSPACE=alias,
                   REL_AI_MCP_READ_PATHS=json.dumps([BIG, SMALL]))
        before = snapshot(root)
        bytes_returned = []
        empty_skipped_absent = []
        with subprocess.Popen([service, "--public", assets, "--port", "0", "--managed", "--mcp-config", config],
                              cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                port = transport["ready_port"](process.stdout)
                for number, (form, expected) in enumerate(CASES, 1):
                    selector = str(project) if number == 2 else alias
                    result, body = http["local_call"](port, token, number, "relai_read", {
                        "workspace": selector, "maxBytes": 1000, "guidanceMode": "compact", **form,
                    }, helper)
                    records = body.get("items", [])
                    check(body.get("requestedCount") == body.get("returnedCount") == len(records) == 2
                          and body.get("skipped", []) == [] and not body.get("partial")
                          and body.get("truncated") is not True, "expected two complete ordinary Read items")
                    omitted = "skipped" not in body
                    check(not require_omission or omitted, "complete compact response retained empty skipped")
                    for row, (label, end) in zip(records, expected, strict=True):
                        selected = "\r\n".join(LINES[label][:end]) + "\r\n"
                        source = DATA[label]
                        check(row.get("type") == "file" and row.get("path") == label and row.get("content") == selected
                              and row.get("bytes") == len(source) and row.get("sha256") == hashlib.sha256(source).hexdigest()
                              and row.get("returnedBytes") == len(selected.encode("utf-8"))
                              and row.get("lineRange") == {"startLine": 1, "endLine": end, "totalLines": len(LINES[label]) + 1}
                              and row.get("truncated") is False,
                              "end-only default, request order, CRLF bytes or whole-file digest did not match")
                        check(row.get("writeHint") == (HINT if label == BIG else None) and "writeGuidance" not in row,
                              "compact advice must remain based on file shape, not selected lines")
                    output = json.dumps(result, ensure_ascii=False)
                    check(not any(marker in output for marker in (str(root), token, NEIGHBOR, MARK)),
                          "private output exposed an unselected or ungranted fixture value")
                    bytes_returned.append([item["returnedBytes"] for item in records])
                    empty_skipped_absent.append(omitted)
                for number, selector in enumerate([str(root / "home"), str(root / "unconfigured")], 10):
                    http["local_call"](port, token, number, "relai_read", {
                        "workspace": selector, "paths": [SMALL]
                    }, helper, expected_error=(-32602, "Read denied or file unavailable."))
                http["local_call"](port, "a" * 64 if token != "a" * 64 else "b" * 64, 12, "relai_read", {
                    "workspace": str(project), "paths": [SMALL],
                }, helper, expected_error=(-32001, "Unauthorized"), expected_status=401)
                process.stdin.close()
                check(process.wait(timeout=TIMEOUT) == 0, "managed service did not exit cleanly at stdin EOF")
                check(not process.stdout.read(1) and not process.stderr.read(1), "unexpected output after ready")
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=TIMEOUT)
        check(snapshot(root) == before, "the disposable project or profile changed")
    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "positive_authorized_posts": 2, "private_denied_posts": 3, "response_drained_socket_eofs": 5, "authorized_configured_path": True, "granted_regular_files": 2,
        "selected_crlf_utf8_bytes_in_request_order": bytes_returned, "line_start_defaults_verified": True,
        "compact_hint_only_on_large_file": True, "full_file_digests_matched": True,
        "empty_skipped_absent": empty_skipped_absent, "fixture_unchanged": True, "managed_clean_eof": True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="compiled Linux relai-service")
    parser.add_argument("--assets", type=Path, required=True, help="matched release public graph")
    parser.add_argument("--sha256", help="optional exact SHA-256 of the service")
    parser.add_argument("--expect-skipped-absent", action="store_true")
    args = parser.parse_args()
    try:
        folder = Path(__file__).resolve().parent
        helper = runpy.run_path(str(folder / "backend-smoke.py"))
        transport = runpy.run_path(str(folder / "backend-transport-smoke.py"))
        http = runpy.run_path(str(folder / "backend-http-workflow-smoke.py"))
        service = args.service.resolve(strict=True)
        helper["check"](service.is_file() and os.access(service, os.X_OK), "expected built Linux service")
        receipt = run(service, args.assets.resolve(strict=True), args.sha256, args.expect_skipped_absent,
                      helper, transport, http)
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        parser.exit(1, f"Linux compact HTTP range smoke failed: {exc}\n")
    print(json.dumps(receipt, sort_keys=True))


if __name__ == "__main__":
    main()
