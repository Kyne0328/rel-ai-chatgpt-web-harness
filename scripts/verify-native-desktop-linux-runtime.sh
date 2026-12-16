#!/usr/bin/env bash
# CI-only: qualify the exact already-built candidate in a fresh runtime root.
set -euo pipefail

if [[ ${GITHUB_ACTIONS:-} != true || ${RUNNER_ENVIRONMENT:-} != github-hosted ||
      ${GITHUB_REF:-} != refs/heads/rust-port ]]; then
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
trap cleanup EXIT
install -Dm644 "$1" "$work/build/relai-native.deb"
# Trust comes from Canonical's signed archive keyrings in the base root. The
# public CA bundle is needed for HTTPS transport from the minimal image only.
install -Dm644 /etc/ssl/certs/ca-certificates.crt "$work/build/archive-ca.pem"
install -Dm644 rust-port/backend/tests/backend-smoke.py "$work/smoke/backend-smoke.py"
install -Dm644 rust-port/backend/tests/backend-granted-read-smoke.py "$work/smoke/backend-granted-read-smoke.py"
install -Dm644 scripts/smoke-installed-native-desktop-linux.py "$work/smoke/desktop-smoke.py"
# The only image build inputs are these two verified package/bootstrap files.
# The bind-mounted archive and CA never enter the image filesystem layers.
runtime_phase image-build 67m env DOCKER_BUILDKIT=1 docker build \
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
# Prefetch via the signed snapshot before each install. Apt then uses its verified
# local cache and the original local DEB pathname, with no second retry loop.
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
        timeout --kill-after=5s "$budget" "${apt[@]}" "$@" || status=$?; \
        if ((status != 0)); then \
            printf 'RELAI_DEB_APT_BLOCKED phase=%s exit=%s archive=%s snapshot=%s\n' "$phase" "$status" "$ARCHIVE_SHA" "$snapshot" >&2; \
            return "$status"; \
        fi; \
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
    apt_phase signed-index-update 4m -o APT::Update::Error-Mode=any update; \
    metadata="/var/lib/apt/lists/snapshot.ubuntu.com_ubuntu_${snapshot}_dists"; \
    printf '%s  %s\n' \
        cdb2f31d809f589719a53c6ad15f255b27569c4059542ada282aaa21b8e164b0 "${metadata}_noble_InRelease" \
        b0ae47091527db697b68d30f8cb95fec49bd2d0e8db39543ef206a3394aaae47 "${metadata}_noble-updates_InRelease" \
        58485edbf4b1f531eda35ab6533a1bab5d2425bd0bf9661bb58b35d4faccb281 "${metadata}_noble-security_InRelease" \
        | sha256sum --check; \
    printf 'RELAI_DEB_PINNED_INDEX archive=%s snapshot=%s\n' "$ARCHIVE_SHA" "$snapshot"; \
    apt_phase declared-download 45m install --yes --no-install-recommends --download-only /tmp/relai-native.deb; \
    apt_phase declared-install 2m -o Acquire::Retries=0 install --yes --no-install-recommends /tmp/relai-native.deb; \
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
    apt_phase display-download 595s install --yes --no-install-recommends --download-only "${display[@]}"; \
    apt_phase display-install 1m -o Acquire::Retries=0 install --yes --no-install-recommends "${display[@]}"; \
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
    /usr/bin/python3 /proof/backend-smoke.py "$mcp" --sha256 "$mcp_sha" --expect-no-read-grant
    /usr/bin/python3 /proof/backend-granted-read-smoke.py "$mcp" --sha256 "$mcp_sha"
    GSETTINGS_BACKEND=memory dbus-run-session -- xvfb-run --auto-servernum \
      --server-args="-screen 0 1280x900x24 -nolisten tcp" \
      /usr/bin/python3 /proof/desktop-smoke.py "$desktop_sha"
    printf "RELAI_DEB_CLEAN_RUNTIME=metadata-only+explicit-read,healthy-project,normal-close,owned-drain archive=%s\n" "$archive_sha"
  ' _ "$archive_sha" "$desktop_sha" "$mcp_sha"
