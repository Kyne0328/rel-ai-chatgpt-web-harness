import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (relative) => fs.readFileSync(path.join(root, relative), 'utf8');
const workflow = read('.github/workflows/rust-native-appimage.yml');
const packager = read('scripts/package-native-desktop-appimage.py');
const smoke = read('scripts/smoke-native-appimage-linux.py');
const layout = read('crates/relai-desktop/src/service_runtime/appimage_layout.rs');
const runtime = read('crates/relai-desktop/src/service_runtime.rs');
const identity = JSON.parse(read('release-linux-identity.json'));
const license = fs.readFileSync(path.join(root, 'vendor/appimage/type2-runtime-LICENSE'));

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
assert.match(workflow, /FUSERMOUNT_PROG=\%s/);
assert.match(workflow, /squashfs-tools squashfuse fuse3/);
assert.match(workflow, /RELAI_FUSE_SANITY=mounted-and-read/);
assert.match(workflow, /blocked-device-or-mount-permission/);
assert.match(workflow, /cleanup-failed/);
assert.match(workflow, /trap cleanup_fuse_probe EXIT/);
assert.match(workflow, /mktemp -d "\$RUNNER_TEMP\/relai-fuse-probe\.XXXXXX"/);
assert.match(workflow, /squashfuse -f -o ro/);
assert.doesNotMatch(workflow, /rm -rf "\$fuse_probe"/);
assert.match(workflow, /not an extraction\/run fallback/);
assert.match(workflow, /image="\$RUNNER_TEMP\/Rel\.AI-MCP-\$version-linux-x64\.AppImage"/);
assert.doesNotMatch(workflow, /electron:dist|electron-builder|release\.yml/);

assert.match(packager, /Rel\.AI-MCP-\{version\}-linux-x64\.AppImage/);
assert.match(packager, /runtime-x86_64/);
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
assert.match(smoke, /AppImage payload is not mounted read-only/);
assert.match(smoke, /request_normal_close/);
assert.match(smoke, /not os\.path\.ismount\(mount\)/);
assert.doesNotMatch(smoke, /APPIMAGE_EXTRACT_AND_RUN|--appimage-extract/);

assert.match(layout, /kind != b"fuse\.squashfuse"/);
assert.match(layout, /fields\[separator \+ 2\] != b"squashfuse"/);
assert.match(runtime, /native HTTP service resource root is not the mounted AppImage payload/);

console.log('Native AppImage packaging contract passed.');
