#!/usr/bin/env bash
# CI-only: qualify the exact already-built candidate in a fresh runtime root.
set -euo pipefail

if [[ ${GITHUB_ACTIONS:-} != true || ${RUNNER_ENVIRONMENT:-} != github-hosted ||
      ${GITHUB_REF:-} != refs/heads/rust-port || ${GITHUB_JOB:-} != debian-candidate ||
      ${RUNNER_OS:-} != Linux || ${RUNNER_ARCH:-} != X64 ]]; then
  echo 'The clean .deb gate runs only on the disposable rust-port hosted runner.' >&2
  exit 1
fi
if [[ $# != 3 || ! -f $1 || -L $1 || ! $2 =~ ^[a-f0-9]{64}$ || ! $3 =~ ^[a-f0-9]{64}$ ]]; then
  echo 'Expected the exact candidate .deb, desktop SHA-256, and MCP SHA-256.' >&2
  exit 2
fi

archive_sha=$(sha256sum "$1" | cut -d ' ' -f1)
desktop_sha=$2
mcp_sha=$3
work=$(mktemp -d "${RUNNER_TEMP:?}/relai-runtime.XXXXXXXX")
image="relai-native-runtime:${GITHUB_RUN_ID:?}-${GITHUB_RUN_ATTEMPT:?}"
cleanup() {
  timeout --kill-after=3s 10s docker image rm "$image" >/dev/null 2>&1 || true
  rm -rf -- "$work"
}

# Keep a phase-specific failure in the job log even if Docker or the archive
# stalls. The workflow step has a slightly larger backstop than these budgets.
runtime_phase() {
  local phase=$1 budget=$2 status=0
  shift 2
  printf 'RELAI_DEB_CLEAN_RUNTIME_PHASE phase=%s budget=%s archive=%s\n' "$phase" "$budget" "$archive_sha"
  timeout --kill-after=10s "$budget" "$@" || status=$?
  if ((status != 0)); then
    printf 'RELAI_DEB_CLEAN_RUNTIME_BLOCKED phase=%s exit=%s archive=%s\n' "$phase" "$status" "$archive_sha" >&2
    return "$status"
  fi
}
# Only the observed Docker Hub source-metadata throttle can be retried.
# A plain-progress line outside the small pre-RUN grammar is an ambiguous
# attempt. In particular, do not replay an APT or package installation.
base_metadata_throttled() {
  local recipe=$1 log=$2 comment base size line vertex progress metadata='' failed='' final=''
  local reason='failed to authorize: failed to fetch oauth token: unexpected status from POST request to https://auth.docker.io/token: 429 Too Many Requests: too many failed login attempts for username or IP address'
  local -A steps=()
  { IFS= read -r comment && IFS= read -r base; } < "$recipe" || return 1
  [[ $base =~ ^FROM\ (docker[.]io/library/ubuntu@sha256:[0-9a-f]{64})$ ]] || return 1
  base=${BASH_REMATCH[1]}
  size=$(stat -c %s -- "$log") || return 1
  [[ $size -le 16384 ]] || return 1
  while IFS= read -r line || [[ -n $line ]]; do
    if [[ $line =~ ^#([1-9][0-9]{0,3})\ (.*)$ ]]; then
      vertex=${BASH_REMATCH[1]}
      progress=${BASH_REMATCH[2]}
      case $progress in
        '[internal] load build definition from Dockerfile')
          [[ -z ${steps[$vertex]+set} ]] || return 1
          steps[$vertex]=dockerfile ;;
        "[internal] load metadata for $base")
          [[ -z $metadata || $metadata == "$vertex" ]] || return 1
          [[ ${steps[$vertex]:-metadata} == metadata ]] || return 1
          metadata=$vertex
          steps[$vertex]=metadata ;;
        '[auth] library/ubuntu:pull token for registry-1.docker.io')
          [[ -z ${steps[$vertex]+set} ]] || return 1
          steps[$vertex]=auth ;;
        'transferring dockerfile: '*)
          [[ ${steps[$vertex]:-} == dockerfile && $progress =~ ^transferring\ dockerfile:\ [0-9]+([.][0-9]+)?[kM]?B\ done$ ]] || return 1 ;;
        'DONE '*)
          [[ ${steps[$vertex]:-} =~ ^(dockerfile|auth)$ && $progress =~ ^DONE\ [0-9]+([.][0-9]+)?s$ ]] || return 1 ;;
        '...')
          [[ $vertex == "$metadata" ]] || return 1 ;;
        "ERROR: $reason")
          [[ $vertex == "$metadata" && -z $failed ]] || return 1
          failed=$vertex ;;
        *) return 1 ;;
      esac
      continue
    fi
    case $line in
      ''|'#0 building with "default" instance using docker driver'|'------'|'--------------------'|'Dockerfile:2') ;;
      " > [internal] load metadata for $base:"|"   1 |     $comment"|"   2 | >>> FROM $base") ;;
      '   3 |     ARG ARCHIVE_SHA'|'   4 |     ARG DESKTOP_SHA') ;;
      "ERROR: failed to build: failed to solve: $base: failed to resolve source metadata for $base: $reason")
        [[ -n $failed && -z $final ]] || return 1
        final=$line ;;
      *) return 1 ;;
    esac
  done < "$log"
  [[ -n $metadata && -n $failed && -n $final ]]
}

build_with_metadata_retry() {
  local recipe=$1 first_log=$2 archive=$3
  local -a statuses
  shift 3
  cat > "$recipe" || return
  if "$@" < "$recipe" 2>&1 | tee -- "$first_log"; then
    return 0
  else
    statuses=("${PIPESTATUS[@]}")
  fi
  ((statuses[1] == 0)) || return "${statuses[1]}"
  if ((statuses[0] != 1)) || ! base_metadata_throttled "$recipe" "$first_log"; then
    return "${statuses[0]}"
  fi
  printf 'RELAI_DEB_CLEAN_RUNTIME_RETRY phase=base-metadata attempt=2 backoff=60s archive=%s\n' "$archive"
  sleep 60 || return
  "$@" < "$recipe"
}
export -f base_metadata_throttled build_with_metadata_retry

trap cleanup EXIT
# Use a fresh client and only the disposable runner's local Docker daemon.
# A public, digest-pinned base must not depend on inherited Hub credentials.
unset DOCKER_CONTEXT DOCKER_AUTH_CONFIG DOCKER_TLS_VERIFY DOCKER_CERT_PATH BUILDX_BUILDER BUILDKIT_HOST
export DOCKER_HOST=unix:///var/run/docker.sock DOCKER_CONFIG="$work/docker-client"
mkdir -m 700 "$DOCKER_CONFIG"

# Docker's documented registry mirror preserves the Docker Hub FROM digest.
# Only the runner daemon sees this setting, never the package or build context.
mirror_state() {
  timeout --kill-after=2s 10s docker info --format '{{json .RegistryConfig.Mirrors}}' 2>/dev/null |
    jq -esr '
      if length != 1 then error("unexpected mirror response") else .[0] end |
      if . == null or (type == "array" and all(.[]; type == "string")) then
        if .[0] == "https://mirror.gcr.io" or .[0] == "https://mirror.gcr.io/" then "ready" else "needed" end
      else error("unexpected mirror settings") end' 2>/dev/null
}
state=$(mirror_state)
if [[ $state == needed ]]; then
  # Keep existing daemon options private; validate an atomic replacement.
  timeout --kill-after=2s 15s sudo -n /usr/bin/python3 -I - >/dev/null 2>&1 <<'MIRROR'
import json
import os
from pathlib import Path
import subprocess
import tempfile

def distinct(pairs):
    if len(dict(pairs)) != len(pairs):
        raise ValueError("duplicate daemon key")
    return dict(pairs)

def with_mirror(raw):
    config = json.loads(raw, object_pairs_hook=distinct)
    mirrors = config.get("registry-mirrors", [])
    if not isinstance(mirrors, list) or not all(isinstance(m, str) for m in mirrors):
        raise ValueError("invalid mirror settings")
    first = "https://mirror.gcr.io"
    config["registry-mirrors"] = [first] + [m for m in mirrors if m not in (first, first + "/")]
    return json.dumps(config, allow_nan=False) + "\n"

target = Path("/etc/docker/daemon.json")
target.parent.mkdir(mode=0o755, exist_ok=True)
if target.parent.is_symlink() or target.is_symlink() or (target.exists() and not target.is_file()):
    raise SystemExit(1)
updated = with_mirror(target.read_bytes() if target.exists() else b"{}")
with tempfile.TemporaryDirectory(dir=target.parent) as directory:
    pending = Path(directory) / "daemon.json"
    pending.touch(mode=0o600)
    pending.write_text(updated)
    subprocess.run(["/usr/bin/dockerd", "--validate", "--config-file", pending], check=True, timeout=8)
    os.replace(pending, target)
MIRROR
  timeout --kill-after=2s 40s sudo -n /usr/bin/systemctl restart docker.service >/dev/null 2>&1
  state=$(mirror_state)
fi
[[ $state == ready ]] || exit 1
echo 'RELAI_DEB_BASE_MIRROR=google-dockerhub-cache digest-pinned'
install -Dm644 "$1" "$work/build/relai-native.deb"
# Trust comes from Canonical's signed archive keyrings in the base root. The
# public CA bundle is needed for HTTPS transport from the minimal image only.
install -Dm644 /etc/ssl/certs/ca-certificates.crt "$work/build/archive-ca.pem"
# Keep the proof's manifest adjacent to its original repository-relative
# test layout, on the existing read-only mount and outside the built image.
install -Dm644 release-manifest.json "$work/smoke/release-manifest.json"
install -Dm644 rust-port/backend/tests/backend-smoke.py "$work/smoke/rust-port/backend/tests/backend-smoke.py"
install -Dm644 rust-port/backend/tests/backend-granted-read-smoke.py "$work/smoke/rust-port/backend/tests/backend-granted-read-smoke.py"
install -Dm644 scripts/smoke-installed-native-desktop-linux.py "$work/smoke/desktop-smoke.py"
# The only image build inputs are these two verified package/bootstrap files.
# The bind-mounted archive and CA never enter the image filesystem layers.
# One timeout covers the initial build, any backoff and the final attempt.
runtime_phase image-build 67m bash -euo pipefail -c 'build_with_metadata_retry "$@"' bash \
  "$work/Dockerfile" "$work/build-first.log" "$archive_sha" env DOCKER_BUILDKIT=1 docker build \
  --platform linux/amd64 --progress=plain --no-cache --tag "$image" \
  --build-arg "ARCHIVE_SHA=$archive_sha" \
  --build-arg "DESKTOP_SHA=$desktop_sha" --build-arg "MCP_SHA=$mcp_sha" \
  -f - "$work/build" <<'DOCKERFILE'
# Docker Official Image ubuntu:noble-20261120.1, the exact Linux amd64 manifest.
FROM docker.io/library/ubuntu@sha256:b7521181b30c566b297c6b60a0a59124213353c05552c67c76285ffef2866486
ARG ARCHIVE_SHA
ARG DESKTOP_SHA
ARG MCP_SHA
SHELL ["/bin/bash", "-euo", "pipefail", "-c"]
# Reject SDKs, not the pinned systemd-dev dependency (D-Bus and unit metadata only).
# Prefetch the signed declared plan with four bounded workers. APT still
# installs the exact local archive with downloads disabled and verifies closure.
# APT --no-download requires the verified local archive at its planned cache basename.
# APT quotes source-name plus and archive filename tilde as %2b and %7e.
# Fetch the one previously corrupt fixture package in isolation, with no resume.
# Retry only an outer timeout, in a fresh partial path. Both attempts, their
# kill grace and the bulk display download share the same 12-minute allocation.
RUN --mount=type=bind,source=relai-native.deb,target=/tmp/relai-native.deb,readonly \
    --mount=type=bind,source=archive-ca.pem,target=/tmp/archive-ca.pem,readonly \
    export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8; \
    snapshot=20261205T000000Z; \
    origin="https://snapshot.ubuntu.com/ubuntu/$snapshot/"; \
    printf '%s\n' "Types: deb" "URIs: $origin" "Suites: noble noble-updates noble-security" \
        "Components: main universe" "Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg" \
        "Snapshot: no" > /etc/apt/sources.list.d/ubuntu.sources; \
    apt=(apt-get -o Acquire::Retries=2 -o Acquire::https::Timeout=20 -o Acquire::https::CaInfo=/tmp/archive-ca.pem); \
    apt_phase() { \
        local phase=$1 budget=$2 status=0; shift 2; \
        printf 'RELAI_DEB_APT_PHASE phase=%s budget=%s archive=%s snapshot=%s\n' "$phase" "$budget" "$ARCHIVE_SHA" "$snapshot"; \
        timeout --kill-after=5s "$budget" "$@" || status=$?; \
        if ((status != 0)); then \
            printf 'RELAI_DEB_APT_BLOCKED phase=%s exit=%s archive=%s snapshot=%s\n' "$phase" "$status" "$ARCHIVE_SHA" "$snapshot" >&2; \
            return "$status"; \
        fi; \
    }; \
    parse_declared_snapshot_plan() { \
        local plan=$1 origin=$2 archive_name=$3 archive_size=$4; \
        local line uri name size sha local_count=0 count=0 bytes=0; \
        local row="^'([^']+)' ([^ ]+) ([1-9][0-9]{0,8}) (SHA256:[a-f0-9]{64})?$"; \
        local deb='^[a-z0-9][a-z0-9+.-]*_([A-Za-z0-9.+:~_-]|%3[aA]|%2[bB])+_(amd64|all)[.]deb$'; \
        local pool='^(main|universe)/[a-z0-9][a-z0-9+.-]*/[a-z0-9]([a-z0-9+.-]|%2[bB])*/([A-Za-z0-9.+~_-]|%3[aA]|%2[bB]|%7[eE])+[.]deb$'; \
        local -A names=() uris=(); \
        local -a items=(); \
        (( ${#plan} <= 262144 )) || return 1; \
        while IFS= read -r line; do \
            [[ "$line" =~ $row ]] || return 1; \
            uri=${BASH_REMATCH[1]} name=${BASH_REMATCH[2]} size=${BASH_REMATCH[3]} sha=${BASH_REMATCH[4]}; \
            [[ "$name" =~ $deb ]] || return 1; \
            if [[ "$uri" == file:/tmp/relai-native.deb ]]; then \
                [[ "$name" == "$archive_name" && "$size" == "$archive_size" && -z "$sha" ]] || return 1; \
            else \
                [[ "$uri" == "$origin"pool/* && "${uri#"$origin"pool/}" =~ $pool && -n "$sha" ]] || return 1; \
            fi; \
            [[ -z "${names[$name]+present}" && -z "${uris[$uri]+present}" ]] || return 1; \
            names[$name]=1 uris[$uri]=1; \
            if [[ "$uri" == file:/tmp/relai-native.deb ]]; then \
                local_count=$((local_count + 1)); \
                continue; \
            fi; \
            count=$((count + 1)); \
            bytes=$((bytes + size)); \
            ((count <= 384 && size <= 67108864 && bytes <= 402653184)) || return 1; \
            items+=("$uri" "$name" "$size" "$sha"); \
        done <<<"$plan"; \
        ((local_count == 1 && count > 0)) || return 1; \
        printf 'RELAI_DEB_DECLARED_SNAPSHOT_PLAN files=%s bytes=%s\n' "$count" "$bytes" >&2; \
        printf '%s\0' "${items[@]}"; \
    }; \
    declared_snapshot_carrier() { \
        local base=https://snapshot.ubuntu.com/ubuntu/20261205T000000Z/pool; \
        local dbus=dbus-session-bus-common_1.14.10-4ubuntu4.1_all.deb; \
        local systemd=systemd-dev_255.4-1ubuntu8.19_all.deb; \
        : "Only exact signed-plan rows with independently matched immutable Canonical bytes have a carrier"; \
        case "${5:-none} $1 $2 $3 $4" in \
            "empty-503 $base/main/d/dbus/$dbus $dbus 80550 SHA256:aa88bf2f2107e7d948d0e01001b447fc6cae81b285a6e7daf33dcb62737de62f") \
                printf '%s' "https://launchpadlibrarian.net/742976066/$dbus" ;; \
            "empty-503 $base/main/s/systemd/$systemd $systemd 107504 SHA256:f476e942684b1dc5a17ddfc5f375047bcdfe50f9ef57a43dcd74a18c93906622") \
                printf '%s' "https://launchpadlibrarian.net/883780410/$systemd" ;; \
            "short-deadline $base/main/l/llvm-toolchain-20/libllvm20_20.1.2-0ubuntu1%7e24.04.3_amd64.deb libllvm20_1%3a20.1.2-0ubuntu1~24.04.3_amd64.deb 30574382 SHA256:f018e71c72c7a4742fb1aff9dc98b45586f42e6ea464d4918af7e3772b7f0658") \
                printf '%s' "https://launchpadlibrarian.net/861041944/libllvm20_20.1.2-0ubuntu1~24.04.3_amd64.deb" ;; \
            "short-deadline $base/main/w/webkit2gtk/libwebkit2gtk-4.1-0_2.52.6-0ubuntu0.24.04.2_amd64.deb libwebkit2gtk-4.1-0_2.52.6-0ubuntu0.24.04.2_amd64.deb 25528614 SHA256:0f0278776be4250283a2120e849f9d0d856d5f3e45e886e2ced92fa93f58a969") \
                printf '%s' "https://launchpadlibrarian.net/883816542/libwebkit2gtk-4.1-0_2.52.6-0ubuntu0.24.04.2_amd64.deb" ;; \
            *) return 1 ;; \
        esac; \
    }; \
    fetch_declared_snapshot_file() { \
        local uri=$1 name=$2 size=$3 sha=$4 attempt status partial log target cause log_size retained partial_size; \
        local request carrier trigger clean_503=0 clean_deadline=0; \
        local -a carrier_options=(); \
        local integrity='Hash Sum mismatch|unexpected size|Hashes of expected file'; \
        local unavailable='^  503  Service Unavailable( \[IP: [a-fA-F0-9.:]+ [0-9]+\])?$'; \
        local gateway='^  (502  Bad Gateway|504  Gateway Timeout) \[IP: [a-fA-F0-9.:]+ 443\]$'; \
        local -a failure=(); \
        target="/var/cache/apt/archives/$name"; \
        [[ ! -e "$target" && ! -L "$target" ]] || return 1; \
        for attempt in 1 2 3; do \
            partial="/var/cache/apt/archives/partial/$name.relai-$attempt"; \
            log="$partial.log"; \
            [[ ! -e "$partial" && ! -L "$partial" && ! -e "$partial.FAILED" && ! -L "$partial.FAILED" \
               && ! -e "$log" && ! -L "$log" ]] || return 1; \
            request=$uri; \
            trigger=none; \
            if ((clean_503 == 2)); then trigger=empty-503; fi; \
            if ((clean_deadline == 2)); then trigger=short-deadline; fi; \
            if ((attempt == 3)) && [[ "$trigger" != none ]] \
               && carrier=$(declared_snapshot_carrier "$uri" "$name" "$size" "$sha" "$trigger"); then \
                request=$carrier; \
                carrier_options=(-o Acquire::https::AllowRedirect=false); \
                printf 'RELAI_DEB_APT_ARCHIVE_CARRIER package=%s attempt=%s source=canonical-librarian\n' "$name" "$attempt" >&2; \
            fi; \
            : "Allow ordinary HTTPS cache reuse only for signed, digest-pinned pool payloads"; \
            if timeout --foreground --kill-after=5s 75s /usr/lib/apt/apt-helper -o Acquire::Retries=0 \
                -o Acquire::https::Timeout=75 -o Acquire::https::No-Cache=false \
                -o Acquire::https::CaInfo=/tmp/archive-ca.pem "${carrier_options[@]}" \
                download-file "$request" "$partial" "$sha" >"$log" 2>&1; then \
                [[ -f "$partial" && ! -L "$partial" && "$(stat -c %s "$partial")" == "$size" ]] || return 1; \
                printf '%s  %s\n' "${sha#SHA256:}" "$partial" | sha256sum --check --strict --status || return 1; \
                mv -T -- "$partial" "$target" || return 1; \
                rm -- "$log"; \
                return; \
            else \
                status=$?; \
            fi; \
            : "Diagnose even the final failure, without printing or trusting the apt transcript for admission"; \
            cause=other; \
            if ((status == 124)); then cause=deadline; fi; \
            if [[ -f "$log" && ! -L "$log" ]] && log_size=$(stat -c %s -- "$log" 2>/dev/null); then \
                if ((log_size > 16384)); then cause=log-limit; \
                elif head -c 16384 -- "$log" 2>/dev/null | grep -aE "$integrity" >/dev/null; then cause=integrity; \
                elif ((status == 100)) && head -c 16384 -- "$log" 2>/dev/null | grep -aE "$unavailable" >/dev/null; then cause=http-503; fi; \
            else cause=log-unavailable; fi; \
            retained=absent; \
            if [[ -e "$partial" || -L "$partial" ]]; then \
                retained=unknown; \
                if [[ -f "$partial" && ! -L "$partial" ]] && partial_size=$(stat -c %s -- "$partial" 2>/dev/null); then \
                    if ((partial_size == 0)); then retained=empty; \
                    elif ((partial_size < size)); then retained=short; \
                    elif ((partial_size == size)); then retained=expected; \
                    else retained=oversize; fi; \
                fi; \
            fi; \
            : "Only retry a complete APT gateway error for this same URL, with no retained bytes"; \
            if ((status == 100)) && [[ "$cause" == other && "$request" == "$uri" && "$retained" == absent \
               && ! -e "$partial.FAILED" && ! -L "$partial.FAILED" ]]; then \
                mapfile -t failure < <(head -c 16384 -- "$log"); \
                if ((${#failure[@]} == 4)) && [[ "${failure[0]}" == "Err:1 $uri" && "${failure[1]}" =~ $gateway \
                   && "${failure[2]}" == "E: Failed to fetch $uri${failure[1]}" && "${failure[3]}" == 'E: Download Failed' \
                   && "$(wc -l <"$log")" == 4 && "$(printf '%s\n' "${failure[@]}" | wc -c)" == "$log_size" ]]; then \
                    cause="http-${failure[1]:2:3}"; \
                fi; \
            fi; \
            printf 'RELAI_DEB_APT_ARCHIVE_FAILED package=%s attempt=%s exit=%s cause=%s retained=%s\n' \
                "$name" "$attempt" "$status" "$cause" "$retained" >&2; \
            if ((attempt == 3)) || grep -Eq "$integrity" "$log"; then return 1; fi; \
            if ((status != 124)) && [[ "$cause" != http-502 && "$cause" != http-504 ]] \
               && { ((status != 100)) || ! grep -Eq "$unavailable" "$log"; }; then return 1; fi; \
            if [[ "$cause" == http-503 && "$retained" == absent && ! -e "$partial.FAILED" && ! -L "$partial.FAILED" \
               && "$(grep -acE '^  [1-5][0-9]{2}  ' -- "$log")" == 1 ]]; then \
                clean_503=$((clean_503 + 1)); \
            else clean_503=0; fi; \
            : "Short deadlines can switch only the exact LLVM or WebKit row; never resume or reuse partial bytes"; \
            if [[ "$cause" == deadline && "$retained" == short && ! -e "$partial.FAILED" && ! -L "$partial.FAILED" ]] \
               && head -c 16385 -- "$log" 2>/dev/null \
                  | LC_ALL=C awk -v integrity="$integrity" \
                      '{bytes+=length($0)+1} /^  [1-5][0-9][0-9]  / || $0 ~ integrity {bad=1} END {exit(bad || bytes>16384)}'; then \
                clean_deadline=$((clean_deadline + 1)); \
            else clean_deadline=0; fi; \
            rm -f -- "$partial" "$log" || return 1; \
            sleep "$attempt"; \
        done; \
        return 1; \
    }; \
    stage_declared_local_archive() { \
        local archive=$1 target=$2 digest=$3 partial; \
        [[ ! -e "$target" && ! -L "$target" ]] || return 1; \
        partial=$(mktemp -- "${target%/*}/partial/relai-local.XXXXXXXX") || return 1; \
        if ! install -m 0444 -- "$archive" "$partial" \
            || ! printf '%s  %s\n' "$digest" "$partial" | sha256sum --check --strict --status \
            || ! ln -T -- "$partial" "$target"; then \
            rm -f -- "$partial"; return 1; \
        fi; \
        rm -- "$partial"; \
    }; \
    download_declared_snapshot() { \
        local origin=$1 package=$2 plan archive_version archive_name archive_size; \
        shift 2; \
        shopt -s nullglob; \
        local -a existing=(/var/cache/apt/archives/*.deb); \
        (( ${#existing[@]} == 0 )) || return 1; \
        archive_version=$(dpkg-deb -f /tmp/relai-native.deb Version) || return 1; \
        [[ "$archive_version" =~ ^[0-9][A-Za-z0-9.+~-]{0,127}$ ]] || return 1; \
        archive_name="${package}_${archive_version}_amd64.deb"; \
        archive_size=$(stat -c %s /tmp/relai-native.deb) || return 1; \
        plan=$("$@" -qq -o Acquire::ForceHash=SHA256 --print-uris install --yes --no-install-recommends \
            --download-only /tmp/relai-native.deb) || return 1; \
        parse_declared_snapshot_plan "$plan" "$origin" "$archive_name" "$archive_size" \
            | xargs -0 -r -n 4 -P 4 bash -euo pipefail -c 'fetch_declared_snapshot_file "$@" || exit 255' bash || return 1; \
        stage_declared_local_archive /tmp/relai-native.deb "/var/cache/apt/archives/$archive_name" "$ARCHIVE_SHA"; \
    }; \
    package=relai-mcp-native-cutover; \
    desktop=/usr/bin/relai-desktop; \
    mcp=/usr/libexec/relai-mcp-native-cutover/relai-mcp; \
    absent() { [[ "$(dpkg-query -W -f='${db:Status-Status}' "$1" 2>/dev/null || true)" != installed ]]; }; \
    no_sdk() { \
        installed=$(dpkg-query -W -f='${db:Status-Status} ${Package} ${Version}\n' \
            | sed '/^installed systemd-dev 255\.4-1ubuntu8\.19$/d'); \
        if unexpected=$(grep -E '^installed (.*-dev(-bin)?|(gcc|g\+\+|clang)(-[0-9]+)?|binutils(-.*)?|build-essential|pkg-config|pkgconf(-.*)?|rustc|cargo|nodejs|electron) [^[:space:]]+$' <<<"$installed"); then \
            printf '%s\n' 'Unexpected SDK, build tool or JavaScript runtime:' "$unexpected" >&2; return 1; \
        fi; \
    }; \
    no_sdk; \
    for p in rel-ai-mcp-launcher "$package" libwebkit2gtk-4.1-0 xvfb python3-gi; do absent "$p"; done; \
    printf '%s  %s\n' "$ARCHIVE_SHA" /tmp/relai-native.deb | sha256sum --check; \
    test "$(dpkg-deb -f /tmp/relai-native.deb Package)" = "$package"; \
    test "$(dpkg-deb -f /tmp/relai-native.deb Architecture)" = amd64; \
    plan=$("${apt[@]}" --print-uris update); \
    test "$(grep -Fc "$origin" <<<"$plan")" = "$(wc -l <<<"$plan")"; \
    apt_phase signed-index-update 4m "${apt[@]}" -o APT::Update::Error-Mode=any update; \
    metadata="/var/lib/apt/lists/snapshot.ubuntu.com_ubuntu_${snapshot}_dists"; \
    printf '%s  %s\n' \
        cdb2f31d809f589719a53c6ad15f255b27569c4059542ada282aaa21b8e164b0 "${metadata}_noble_InRelease" \
        b0ae47091527db697b68d30f8cb95fec49bd2d0e8db39543ef206a3394aaae47 "${metadata}_noble-updates_InRelease" \
        58485edbf4b1f531eda35ab6533a1bab5d2425bd0bf9661bb58b35d4faccb281 "${metadata}_noble-security_InRelease" \
        | sha256sum --check; \
    printf 'RELAI_DEB_PINNED_INDEX archive=%s snapshot=%s\n' "$ARCHIVE_SHA" "$snapshot"; \
    export -f parse_declared_snapshot_plan declared_snapshot_carrier fetch_declared_snapshot_file stage_declared_local_archive download_declared_snapshot; \
    apt_phase declared-download 45m bash -euo pipefail -c 'download_declared_snapshot "$@"' bash "$origin" "$package" "${apt[@]}"; \
    apt_phase declared-install 2m "${apt[@]}" -o Acquire::Retries=0 --no-download install --yes --no-install-recommends /tmp/relai-native.deb; \
    test "$(dpkg-query -W -f='${db:Status-Status}' "$package")" = installed; \
    test -z "$(dpkg --audit)"; \
    no_sdk; \
    for executable in "$desktop" "$mcp"; do \
        linked=$(ldd "$executable"); test -n "$linked"; \
        if grep -Fq 'not found' <<<"$linked"; then echo "$linked" >&2; exit 1; fi; \
    done; \
    printf '%s  %s\n%s  %s\n' "$DESKTOP_SHA" "$desktop" "$MCP_SHA" "$mcp" | sha256sum --check; \
    printf 'RELAI_DEB_DECLARED_RUNTIME_ONLY archive=%s ubuntu=24.04 snapshot=%s\n' "$ARCHIVE_SHA" "$snapshot"; \
    dpkg-query -W -f='${binary:Package}=${Version}\n' "$package" libwebkit2gtk-4.1-0; \
    gi_version=3.48.2-1; \
    gi_sha=2a69ad9d8ab3b5801725480986b9abbf83bd4a06c38450fe143f6689d19d4bd8; \
    gi_name="python3-gi_${gi_version}_amd64.deb"; \
    gi_pool="pool/main/p/pygobject/$gi_name"; \
    gi_index=$(apt-cache show --no-all-versions "python3-gi:amd64=$gi_version"); \
    for field in "Package: python3-gi" "Version: $gi_version" "Architecture: amd64" \
        "Filename: $gi_pool" "Size: 232016" "SHA256: $gi_sha"; do \
        test "$(grep -Fxc "$field" <<<"$gi_index")" = 1; \
    done; \
    gi_cache="/var/cache/apt/archives/$gi_name"; \
    test ! -e "$gi_cache"; test ! -L "$gi_cache"; \
    for gi_attempt in 1 2; do \
        gi_partial="/var/cache/apt/archives/partial/$gi_name.attempt-$gi_attempt"; \
        test ! -e "$gi_partial"; test ! -L "$gi_partial"; \
        printf 'RELAI_DEB_APT_PHASE phase=display-python-gi-download budget=55s attempt=%s archive=%s snapshot=%s\n' "$gi_attempt" "$ARCHIVE_SHA" "$snapshot"; \
        if timeout --kill-after=5s 55s /usr/lib/apt/apt-helper -o Acquire::Retries=0 -o Acquire::https::Timeout=60 \
            -o Acquire::https::CaInfo=/tmp/archive-ca.pem -o Acquire::https::No-Cache=true \
            download-file "$origin$gi_pool" "$gi_partial" "SHA256:$gi_sha"; then \
            break; \
        else \
            gi_status=$?; \
        fi; \
        printf 'RELAI_DEB_APT_ATTEMPT_FAILED phase=display-python-gi-download attempt=%s exit=%s archive=%s snapshot=%s\n' "$gi_attempt" "$gi_status" "$ARCHIVE_SHA" "$snapshot" >&2; \
        if ((gi_status != 124 || gi_attempt == 2)); then exit "$gi_status"; fi; \
        rm -f -- "$gi_partial"; \
    done; \
    printf '%s  %s\n' "$gi_sha" "$gi_partial" | sha256sum --check --strict; \
    mv -T -- "$gi_partial" "$gi_cache"; \
    display=(xvfb xauth dbus-x11 at-spi2-core gir1.2-atspi-2.0 libglib2.0-bin "python3-gi:amd64=$gi_version" openbox wmctrl); \
    apt_phase display-download 595s "${apt[@]}" install --yes --no-install-recommends --download-only "${display[@]}"; \
    apt_phase display-install 1m "${apt[@]}" -o Acquire::Retries=0 install --yes --no-install-recommends "${display[@]}"; \
    no_sdk; \
    groupadd --gid 10001 relai-ci; \
    useradd --uid 10001 --gid 10001 --home-dir /home/relai-ci --create-home relai-ci; \
    install -d -m 1777 /tmp/.X11-unix
DOCKERFILE

# No access to the hosted runner's profile, X11 socket, checkout, or network.
# Run the same normal installed executable and existing behavioral checks.
runtime_phase installed-smoke 4m docker run --rm --platform linux/amd64 --network none --cap-drop ALL \
  --security-opt no-new-privileges --shm-size 256m --user 10001:10001 \
  --mount "type=bind,source=$work/build/relai-native.deb,target=/inputs/relai-native.deb,readonly" \
  --mount "type=bind,source=$work/smoke,target=/proof,readonly" \
  --env GITHUB_ACTIONS=true --env RUNNER_ENVIRONMENT=github-hosted --env GITHUB_REF=refs/heads/rust-port \
  --env HOME=/home/relai-ci --env LC_ALL=C.UTF-8 \
  "$image" /bin/bash -euo pipefail -c '
    archive_sha=$1
    desktop_sha=$2
    mcp_sha=$3
    printf "%s  %s\n" "$archive_sha" /inputs/relai-native.deb | sha256sum --check
    mcp=/usr/libexec/relai-mcp-native-cutover/relai-mcp
    /usr/bin/python3 /proof/rust-port/backend/tests/backend-smoke.py "$mcp" --sha256 "$mcp_sha" --expect-no-read-grant
    /usr/bin/python3 /proof/rust-port/backend/tests/backend-granted-read-smoke.py "$mcp" --sha256 "$mcp_sha"
    GSETTINGS_BACKEND=memory dbus-run-session -- xvfb-run --auto-servernum \
      --server-args="-screen 0 1280x900x24 -nolisten tcp" \
      /usr/bin/python3 /proof/desktop-smoke.py "$desktop_sha"
    printf "RELAI_DEB_CLEAN_RUNTIME=metadata-only+explicit-read,healthy-project,normal-close,owned-drain archive=%s\n" "$archive_sha"
  ' _ "$archive_sha" "$desktop_sha" "$mcp_sha"
