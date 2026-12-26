import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { inflateRawSync } from 'node:zlib';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const workflow = read('.github/workflows/rust-native-appimage.yml');
const packager = read('scripts/package-native-desktop-appimage.py');
const smoke = read('scripts/smoke-native-appimage-linux.py');
const desktopMain = read('crates/relai-desktop/src/main.rs');
const layout = read('crates/relai-desktop/src/service_runtime/appimage_layout.rs');
const runtime = read('crates/relai-desktop/src/service_runtime.rs');
const identity = JSON.parse(read('release-linux-identity.json'));
const license = fs.readFileSync(path.join(root, 'vendor/appimage/type2-runtime-LICENSE'));

const type2Lock = 'crates/relai-desktop/packaging/linux/runtime-x86_64.json';
const appImageUpdate = 'crates/relai-desktop/src/appimage_update.rs';
const type2 = JSON.parse(read(type2Lock));
const embeddedLock = read(appImageUpdate).match(/const LOCK: &str = include_str!\("([^"]+)"\);/);
assert.ok(embeddedLock, 'The running-image verifier must embed the shared runtime lock');
assert.equal(path.resolve(root, path.dirname(appImageUpdate), embeddedLock[1]), path.join(root, type2Lock));
const compiler = read('scripts/build-native-appimage-runtime.py');
const sha256File = relative => crypto.createHash('sha256').update(fs.readFileSync(path.join(root, relative))).digest('hex');
assert.equal(type2.source, 'https://github.com/AppImage/type2-runtime/commit/dd6cebedcbddde9c82f89b011e8e1d40b6e43868');
assert.equal(type2.mountId, 'Rel.AI-MCP-' + JSON.parse(read('release-manifest.json')).applicationVersion + '-linux-x64.AppImage');
assert.equal(type2.patchSha256, sha256File('vendor/appimage/relai-type2-runtime-20251108-mount-id.patch'));
assert.equal(type2.recipeSha256, sha256File('vendor/appimage/build-runtime.sh'));
assert.equal(type2.bundledMuslNotice.copyrightSha256, sha256File('vendor/appimage/musl-1.2.6-COPYRIGHT'));
assert.deepEqual(type2.inputs['zlib-1.3.2.tar.gz'], {
  url: 'https://github.com/madler/zlib/releases/download/v1.3.2/zlib-1.3.2.tar.gz',
  sha256: 'bb329a0a2cd0274d05519d61c667c062e06990d72e125ee2dfa8de64f0119d16',
});
const lockDigest = sha256File(type2Lock);
assert(compiler.includes(lockDigest) && packager.includes(lockDigest));
assert(packager.includes('RUNTIME_SHA = "' + type2.sha256 + '"') && packager.includes('RUNTIME_BYTES = ' + type2.size));
assert.equal(type2.licenseSha256, crypto.createHash('sha256').update(license).digest('hex'));
assert.match(workflow, /scripts\/build-native-appimage-runtime\.py/);
assert.doesNotMatch(workflow, /type2-runtime\/releases\/download/);
assert.equal(workflow.match(/scripts\/smoke-native-appimage-linux\.py/g)?.length, 1);
assert.match(smoke, /my-desktop\.AppImage/);
assert.match(workflow, /test\/native-appimage-readiness-unit\.py/);
assert.match(workflow, /"\$feed_owner" "\$stage" "\$version"/);
assert.match(workflow, /permissions:\n {2}contents: read\n\njobs:/);
assert.doesNotMatch(workflow, /actions\/upload-artifact|attest-build-provenance/);

assert.deepEqual(identity, {
  debianPackage: 'rel-ai-mcp-launcher',
  desktopId: 'com.relai.mcp',
  executable: 'rel-ai-mcp',
});

assert.match(workflow, /--no-default-features --features custom-protocol,linux-appimage/);
assert.match(workflow, /package-native-desktop-appimage\.py/);
assert.match(workflow, /smoke-native-appimage-linux\.py/);
assert.match(workflow, /\/dev\/fuse/);
assert.match(workflow, /for candidate in \/usr\/bin\/fusermount3/);
assert.match(workflow, /stat -Lc '%u' "\$candidate"/);
assert.match(workflow, /FUSERMOUNT_PROG=%s/);
assert.match(workflow, /squashfs-tools squashfuse fuse3/);
assert.match(workflow, /RELAI_FUSE_SANITY=mounted-and-read/);
assert.match(workflow, /blocked-device-or-mount-permission/);
assert.match(workflow, /cleanup-failed/);
assert.match(workflow, /trap cleanup_fuse_probe EXIT/);
assert.match(workflow, /mktemp -d "\$RUNNER_TEMP\/relai-fuse-probe\.XXXXXX"/);
assert.match(workflow, /squashfuse -f -o ro/);
assert.doesNotMatch(workflow, /rm -rf "\$fuse_probe"/);
assert.match(workflow, /not an extraction\/run fallback/);
assert.match(workflow, /image="\$stage\/Rel\.AI-MCP-\$version-linux-x64\.AppImage"/);
assert.match(smoke, /held\.samefile\(image\)/);
assert.match(smoke, /flags & os\.O_CLOEXEC/);
assert.match(smoke, /RELAI_NATIVE_APPIMAGE_SOURCE=held-bytes-after-clean-drain/);
assert.match(desktopMain, /RunningImage::capture\(&resource_root\)/);
assert.match(desktopMain, /let stopped = self\.service\.close\(\)/);
assert.match(desktopMain, /let clean = stopped\.clean/);
assert.match(desktopMain, /image\.finish_once\(_clean\)/);
assert.match(smoke, /daemon_fd = os\.pidfd_open\(daemon\)/);
assert.match(smoke, /original_mount_present\(mount_ids\[0\], device=mounted_device\)/);
assert.match(smoke, /verify\(stale, desktop_sha, mcp_sha, substitute=substitute\)/);
assert.match(smoke, /RELAI_NATIVE_APPIMAGE_SOURCE_REJECTED=same-bytes-different-inode/);
assert.match(smoke, /wait_for_owned_mount_drain\(mount, mount_ids\[0\], departed\)/);
assert.match(smoke, /not original_mount_present\(mount_id\) and not os\.path\.ismount\(mount\)/);
assert.doesNotMatch(workflow, /electron:dist|electron-builder|release\.yml/);

assert.match(packager, /Rel\.AI-MCP-\{version\}-linux-x64\.AppImage/);
assert.match(packager, /runtime-x86_64/);
assert.match(packager, /deb\["stage_service_resources"\]\(resources, contract\["resource_root"\], package_role="appimage"\)/);
assert.match(packager, /"-comp", "zstd"/);
assert.doesNotMatch(packager, /"-comp", "xz"/);
assert.match(packager, /run\("unsquashfs", "-offset", str\(len\(runtime\)\)/);
assert.match(packager, /source, actual = image_files\(stage\), image_files\(extracted\)/);
assert.match(packager, /"launchMode": "mounted AppImage, not extract-and-run"/);
assert.match(packager, /public\/assets\/relai-logo-192\.png/);
assert.match(packager, /os\.link\(candidate, args\.output\)/);
assert.doesNotMatch(packager, /node_modules\/electron|electron-builder|electron\/package\.json/);
assert.equal(
  crypto.createHash('sha256').update(license).digest('hex'),
  'aa154fc9070614bbe7921f89db11efd1dba7a1f3a41685958110e2230f9c0ca1',
);

assert.match(smoke, /stat\.S_ISCHR\(Path\("\/dev\/fuse"\)\.stat\(\)\.st_mode\)/);
assert.match(smoke, /def managed_windows_when_ready\(/);
assert.match(smoke, /cannot get client list properties\./);
assert.match(smoke, /def wait_for_ewmh\(/);
assert.match(smoke, /def app_exit_diagnostic\(/);
assert.match(smoke, /APPIMAGE_STARTUP_STAGE_RE = re\.compile/);
assert.match(smoke, /resource-root\|package-verification\|owned-service-start\|window-build/);
assert.match(smoke, /APPIMAGE_STARTUP_STAGE_PREFIX/);
assert.match(smoke, /bounded\.count\(APPIMAGE_STARTUP_STAGE_PREFIX\) != 1/);
assert.match(smoke, /len\(matches\) != 1/);
assert.match(smoke, /startup_stage = None if truncated/);
assert.match(smoke, /startup_stage=\{startup_stage\}/);
assert.match(smoke, /APP_FAILURE_CATEGORIES/);
assert.match(smoke, /FUSE helper/);
assert.match(smoke, /FUSE device access/);
assert.match(smoke, /FUSE mount permission/);
assert.match(smoke, /FUSE mount argument/);
assert.match(smoke, /FUSE mount/);
assert.match(smoke, /AppRun exec/);
assert.match(smoke, /no suitable fusermount/);
assert.match(smoke, /cannot mount appimage/);
assert.match(smoke, /execv error/);
assert.match(smoke, /category=\{category\}/);
assert.match(smoke, /scanned_bytes=\{scanned_bytes\}/);
assert.match(smoke, /truncated=\{/);
assert.doesNotMatch(smoke, /Application output/);
assert.doesNotMatch(smoke, /print\(payload/);
assert.match(smoke, /AppImage payload is not mounted read-only/);

if (process.platform === 'linux') {
  const parserProbe = spawnSync('python3', ['-c', [
    'import io, runpy, sys',
    'module = runpy.run_path(sys.argv[1])',
    'parse = module["_appimage_startup_failure_stage"]',
    'marker = b"RELAI_APPIMAGE_STARTUP_FAILURE_STAGE=window-build\\n"',
    'limit = module["APP_LOG_LIMIT"]',
    'exact = (b"\\n" * (limit - len(marker))) + marker',
    'assert len(exact) == limit and parse(exact) == "window-build"',
    'diagnostic = module["app_exit_diagnostic"](io.BytesIO(exact + b"x"), phase="mounted GUI startup", returncode=101)',
    'assert "truncated=true" in diagnostic and "startup_stage=" not in diagnostic',
    'assert parse(exact[:-1]) is None',
    'assert parse(marker + marker) is None',
    'assert parse(b"RELAI_APPIMAGE_STARTUP_FAILURE_STAGE=window-build\\r\\n") is None',
  ].join('\n'), path.join(root, 'scripts/smoke-native-appimage-linux.py')], {
    encoding: 'utf8',
  });
  assert.equal(parserProbe.status, 0, parserProbe.stderr);

  // Inert archive-tool fixture: the exact packager must append the map
  // before it asks unsquashfs to verify the final bytes.
  const archive = spawnSync('python3', ['-c', [
    'import hashlib, runpy, shutil, sys, tempfile',
    'from pathlib import Path',
    'package = runpy.run_path(sys.argv[1])',
    'builder = runpy.run_path(sys.argv[2])',
    'assert package["RUNTIME_LOCK"] == builder["LOCK"] == Path(sys.argv[3])',
    'write = package["write_image"]',
    'with tempfile.TemporaryDirectory() as temp:',
    '    root = Path(temp); stage = root / "stage"; stage.mkdir()',
    '    (stage / "inert").write_bytes(b"fixture")',
    '    runtime = b"synthetic-runtime"; squashfs = b"\\xa5" * 65537',
    '    image = root / "fixture.AppImage"',
    '    def archive_tool(command, *args):',
    '        if command == "env":',
    '            (root / "payload.squashfs").write_bytes(squashfs)',
    '        else:',
    '            assert command == "unsquashfs" and args[:2] == ("-offset", str(len(runtime)))',
    '            assert len(image.read_bytes()) > len(runtime) + len(squashfs) + 4',
    '            shutil.copytree(stage, args[-2])',
    '    write(stage, image, runtime, root, archive_tool,',
    '          lambda p: hashlib.sha256(p.read_bytes()).hexdigest(), epoch="0")',
    '    sys.stdout.buffer.write(image.read_bytes())',
  ].join('\n'), path.join(root, 'scripts/package-native-desktop-appimage.py'),
  path.join(root, 'scripts/build-native-appimage-runtime.py'), path.join(root, type2Lock)]);
  assert.equal(archive.status, 0, archive.stderr.toString());
  const bytes = archive.stdout;
  const blockMapSize = bytes.readUInt32BE(bytes.length - 4);
  assert(blockMapSize > 0 && blockMapSize <= 4 * 1024 * 1024);
  const mapOffset = bytes.length - blockMapSize - 4;
  assert.deepEqual(bytes.subarray(0, mapOffset), Buffer.concat([
    Buffer.from('synthetic-runtime'), Buffer.alloc(65_537, 0xa5),
  ]));
  const map = JSON.parse(inflateRawSync(bytes.subarray(mapOffset, bytes.length - 4)).toString());
  // Reference BLAKE2b-144 digests from the locked stock blockmap library.
  assert.deepEqual(map, { version: '2', files: [{
    name: 'file', offset: 0, sizes: [32_768, 32_768, 18],
    checksums: ['IATPpSLZ/rGtM19y/taXiZ6e', 'm2K4X2wttLNx2unqp4nP/PQS', '6W7NmxOnzWFQZYcm731b2x3p'],
  }] });

}
assert.match(smoke, /request_normal_close/);
assert.match(smoke, /not os\.path\.ismount\(mount\)/);
assert.doesNotMatch(smoke, /APPIMAGE_EXTRACT_AND_RUN|--appimage-extract/);

assert.match(layout, /const APPIMAGE_BASENAME: &str\s*=\s*concat!\(\s*"Rel\.AI-MCP-"\s*,\s*env!\("CARGO_PKG_VERSION"\)/);
assert.match(layout, /kind\.strip_prefix\(b"fuse\."\) != Some\(APPIMAGE_BASENAME\.as_bytes\(\)\)/);
assert.match(layout, /fields\[separator \+ 2\] != APPIMAGE_BASENAME\.as_bytes\(\)/);
assert.doesNotMatch(layout, /kind != b"fuse\.squashfuse"/);
assert.doesNotMatch(layout, /fields\[separator \+ 2\] != b"squashfuse"/);
assert.match(runtime, /native HTTP service resource root is not the mounted AppImage payload/);
assert.match(desktopMain, /RELAI_APPIMAGE_STARTUP_FAILURE_STAGE=\{stage\}/);
assert.match(desktopMain, /report_appimage_startup_failure\("resource-root"\)/);
assert.match(desktopMain, /report_appimage_startup_failure\("package-verification"\)/);
assert.match(desktopMain, /report_appimage_startup_failure\("owned-service-start"\)/);
assert.match(desktopMain, /report_appimage_startup_failure\("window-build"\)/);

console.log('Native AppImage packaging contract passed.');
