import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { releaseArtifactNames } from '../scripts/release-artifacts.mjs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-release-workflow-'));

try {
  copyFixture();
  verifyPromotionPreflight();
  verifyReleaseBump();
  verifyPackageContracts();
  verifyNativeControllerIntegrity();
  verifyWorkflowContracts();
  verifyTunnelClientTamperDetection();
  verifyReleaseFinalization();
  console.log('Cross-platform release workflow smoke test passed.');
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}

function copyFixture() {
  for (const relativePath of [
    'package.json',
    'package-lock.json',
    'CHANGELOG.md',
    'crates/relai-desktop/tauri.conf.json',
    'crates/relai-desktop/Cargo.toml',
    'crates/relai-desktop/Cargo.lock',
    'release-manifest.json',
    'electron/package.json',
    'electron/package-lock.json',
    'electron/build/installer-icon.ico',
    'electron/build/installer.nsh',
    'electron/build/update-status-helper.ps1',
    'electron/update-status-helper.js',
    'electron/renderer/splash.html',
    'electron/scripts/verify-fuses.js',
    'src/contracts/package.json',
    'src/core/package.json',
    'src/repository/intelligence/package.json',
    'src/ui/package.json',
    'src/packageMetadata.js',
    'src/version.js',
    'src/windows-process-job.ps1',
    'src/windows-process-job-host.cs',
    'src/windows-process-job-host.csproj',
    'src/windows-process-job-host.exe',
    'src/windows-process-job-host.manifest.json',
    'src/windowsProcessJobArtifacts.js',
    'scripts/generate-windows-process-job-native.mjs',
    'scripts/release-check.mjs',
    'scripts/release-finalize.mjs',
    'scripts/promote-release.mjs',
    'scripts/platform-architecture.mjs',
    'scripts/release-bump.mjs',
    'scripts/release-surfaces.mjs',
    'scripts/check-generated.mjs',
    'scripts/electron-package.mjs',
    'scripts/electron-platform.mjs',
    'scripts/release-artifacts.mjs',
    'scripts/prepare-release-assets.mjs',
    'scripts/verify-updater-artifacts.mjs',
    'scripts/verify-fuses.mjs',
    'scripts/verify-macos-release.mjs',
    'scripts/verify-installed-native-desktop-macos.py',
    'scripts/native-macos-dmg-sbom.py',
    'crates/relai-appimage-feed/src/main.rs',
    'crates/relai-appimage-feed/src/windows_archives.rs',
    'crates/relai-appimage-feed/src/mac_dmg.rs',
    'crates/relai-appimage-feed/src/mac_dmg/stage.rs',
    'scripts/validate-installed-release.mjs',
    'scripts/current-unpacked.mjs',
    'scripts/active-controller-guard.mjs',
    '.github/actions/work-history-toolchain/action.yml',
    '.github/workflows/ci.yml',
    '.github/workflows/rust-port-stock-package.yml',
    '.github/workflows/release.yml',
    '.github/workflows/rust-native-desktop-macos-package.yml',
    '.github/workflows/promote-release.yml'
  ]) {
    const source = path.join(root, relativePath);
    const destination = path.join(tmp, relativePath);
    fs.mkdirSync(path.dirname(destination), { recursive: true });
    fs.copyFileSync(source, destination);
  }

  const semverSource = path.join(root, 'node_modules', 'semver');
  const semverDestination = path.join(tmp, 'node_modules', 'semver');
  fs.mkdirSync(path.dirname(semverDestination), { recursive: true });
  fs.cpSync(semverSource, semverDestination, { recursive: true });

  const seedPath = path.join(tmp, 'vendor', 'tunnel-client', 'win32', 'tunnel-client.exe');
  const seedBytes = Buffer.alloc(5 * 1024 * 1024);
  fs.mkdirSync(path.dirname(seedPath), { recursive: true });
  fs.writeFileSync(seedPath, seedBytes);
  fs.writeFileSync(path.join(tmp, 'vendor', 'tunnel-client', 'manifest.json'), `${JSON.stringify({
    version: 'test',
    license: 'Apache-2.0',
    source: 'https://github.com/openai/tunnel-client',
    platforms: {
      win32: {
        file: 'tunnel-client.exe',
        size: seedBytes.length,
        sha256: crypto.createHash('sha256').update(seedBytes).digest('hex')
      }
    }
  }, null, 2)}\n`);
}

function verifyReleaseBump() {
  run('release-check.mjs');
  const changelogPath = path.join(tmp, 'CHANGELOG.md');
  fs.writeFileSync(changelogPath, fs.readFileSync(changelogPath, 'utf8').replace(/\r?\n/g, '\r\n'));
  const [major, minor, patch] = readJson('package.json').version.split('.').map(Number);
  const native = ['tauri.conf.json', 'Cargo.toml', 'Cargo.lock'].map(name => {
    const relative = 'crates/relai-desktop/' + name, file = path.join(tmp, relative);
    const match = name.endsWith('.json') ? /^( {2}"version": ")([^"]+)"/m : /^(name = "relai-desktop"\r?\nversion = ")([^"]+)"/m;
    return { relative, file, match, previous: fs.readFileSync(file, 'utf8') };
  });
  const deferredVersion = `${major}.${minor}.${patch + 1}`;
  const changelogVersion = `${major}.${minor}.${patch + 2}`;

  // Stock's optional beta channel supports SemVer prereleases. Its next
  // numeric-only native packaging gate must never see stale stable metadata.
  const beta = deferredVersion + '-beta.1';
  run('release-bump.mjs', [beta, '--date', '2099-01-01', '--note', 'Beta-channel version surfaces agree']);
  run('release-check.mjs');
  assert.equal(readJson('electron/package.json').version, beta);
  assert.equal(readJson('release-manifest.json').applicationVersion, beta);
  for (const { file, match, previous } of native) {
    assert.equal(fs.readFileSync(file, 'utf8'), previous.replace(match, (_, prefix) => prefix + beta + '"'));
  }
  const invalid = runWithEnv('release-bump.mjs', {}, [deferredVersion + '+build.5', '--no-changelog']);
  assert.notEqual(invalid.status, 0, 'build metadata remains outside the stock bump policy');
  assert.equal(readJson('package.json').version, beta);
  assert.equal(readJson('crates/relai-desktop/tauri.conf.json').version, beta);
  run('release-bump.mjs', [deferredVersion, '--date', '2099-01-01', '--no-changelog']);
  assert.equal(readJson('release-manifest.json').applicationVersion, deferredVersion,
    'release manifest must follow the requested bump even when changelog insertion is intentionally deferred');
  assert.equal(fs.readFileSync(changelogPath, 'utf8').includes(`## [${deferredVersion}]`), false);

  run('release-bump.mjs', [
    changelogVersion,
    '--date', '2099-01-02',
    '--headline', 'Release workflow automation',
    '--note', 'Version files update together',
    '--note', 'Release consistency checks pass after the bump'
  ]);
  run('release-check.mjs');

  // The package generators actually read this Tauri version; never release
  // desktop metadata not backed by its own locked Cargo package version.
  for (const { relative, file, match, previous } of native) {
    const updated = fs.readFileSync(file, 'utf8');
    const substitute = (text, target) => text.replace(match, (_, prefix) => prefix + target + '"');
    assert.equal(updated.match(match)?.[2], changelogVersion);
    assert.equal(updated, substitute(previous, changelogVersion), 'must only rewrite the desktop version: ' + relative);
    try {
      fs.writeFileSync(file, substitute(updated, '0.0.0'));
      for (const rejected of [runWithEnv('release-check.mjs'),
        runWithEnv('release-bump.mjs', {}, [`${major}.${minor}.${patch + 3}`, '--no-changelog'])]) {
        assert.notEqual(rejected.status, 0);
        assert.ok((rejected.stderr + rejected.stdout).includes(relative));
      }
      assert.equal(readJson('package.json').version, changelogVersion, 'native mismatch must fail before stock writes');
    } finally { fs.writeFileSync(file, updated); }
  }
  assert.equal(readJson('package.json').version, changelogVersion);
  const rootLock = readJson('package-lock.json');
  assert.equal(rootLock.packages[''].version, changelogVersion);
  for (const workspacePath of ['src/contracts', 'src/core', 'src/repository/intelligence', 'src/ui']) {
    assert.equal(readJson(`${workspacePath}/package.json`).version, changelogVersion);
    assert.equal(rootLock.packages[workspacePath].version, changelogVersion);
  }
  assert.equal(readJson('electron/package.json').version, changelogVersion);
  assert.equal(readJson('electron/package-lock.json').packages[''].version, changelogVersion);
  assert.equal(readJson('release-manifest.json').applicationVersion, changelogVersion);
  assert.ok(fs.readFileSync(changelogPath, 'utf8').includes(`## [${changelogVersion}] — 2099-01-02`));
}

function verifyReleaseFinalization() {
  const identity = {
    GIT_AUTHOR_NAME: 'Release fixture', GIT_AUTHOR_EMAIL: 'fixture@example.invalid',
    GIT_COMMITTER_NAME: 'Release fixture', GIT_COMMITTER_EMAIL: 'fixture@example.invalid'
  };
  const git = (...args) => {
    const result = spawnSync('git', args, { cwd: tmp, encoding: 'utf8', env: { ...process.env, ...identity } });
    assert.equal(result.status, 0, result.stderr || result.error?.message);
    return result.stdout;
  };
  git('init', '-b', 'main');
  git('config', 'core.hooksPath', '.git/fixture-no-hooks');
  git('config', 'commit.gpgSign', 'false');
  git('add', '--', '.');
  git('commit', '-m', 'Fixture baseline');
  // Fetch only from this disposable local repository. Never push or publish.
  git('remote', 'add', 'origin', '.');
  const before = git('rev-parse', 'HEAD');
  const [major, minor, patch] = readJson('package.json').version.split('.').map(Number);
  const next = `${major}.${minor}.${patch + 1}`;
  run('release-bump.mjs', [next, '--date', '2099-01-01', '--note', 'Fixture release finalization']);
  assert.match(git('status', '--porcelain'), /^ M /, 'version changes have not been staged');
  const manifest = path.join(tmp, 'crates/relai-desktop/Cargo.toml');
  const clean = fs.readFileSync(manifest, 'utf8');
  fs.appendFileSync(manifest, '\n# Unrelated native manifest edit\n');
  const rejected = runWithEnv('release-finalize.mjs', identity, [next, '--skip-tests']);
  assert.notEqual(rejected.status, 0);
  assert.match(rejected.stderr, /permits only the product version change/);
  assert.equal(git('rev-parse', 'HEAD'), before);
  assert.equal(git('diff', '--cached', '--name-only'), '');
  fs.writeFileSync(manifest, clean);
  const result = runWithEnv('release-finalize.mjs', identity, [next, '--skip-tests']);
  assert.equal(result.status, 0, result.stderr || result.error?.message);
  assert.match(git('log', '-1', '--format=%s'), /^Release /);
  assert.equal(git('status', '--porcelain'), '');
}

function verifyNativeControllerIntegrity() {
  run('generate-windows-process-job-native.mjs', ['--check']);
  for (const relative of ['src/windows-process-job-host.exe', 'src/windows-process-job-host.cs']) {
    const file = path.join(tmp, relative);
    const original = fs.readFileSync(file);
    try {
      fs.appendFileSync(file, '\nfixture tamper');
      const result = runWithEnv('generate-windows-process-job-native.mjs');
      assert.notEqual(result.status, 0, 'stale or modified native assets must fail read-only integrity checks');
      assert.match(`${result.stdout}${result.stderr}`, /size mismatch|digest mismatch|source is stale/);
      assert.deepEqual(fs.readFileSync(file), Buffer.concat([original, Buffer.from('\nfixture tamper')]), 'verification must not repair assets');
    } finally { fs.writeFileSync(file, original); }
  }
  run('generate-windows-process-job-native.mjs', ['--check']);
}

function verifyPackageContracts() {
  const rootPackage = readJson('package.json');
  const electronPackage = readJson('electron/package.json');
  const electronLockRoot = readJson('electron/package-lock.json').packages?.[''] || {};
  assert.equal(rootPackage.productName, 'Rel.AI MCP');
  assert.deepEqual(rootPackage.author, { name: 'Kyne', url: 'https://github.com/Kyne0328' });
  assert.deepEqual(electronPackage.author, {
    name: 'Kyne',
    email: 'Kyne0328@users.noreply.github.com',
    url: 'https://github.com/Kyne0328'
  });
  assert.equal(electronPackage.homepage, 'https://github.com/Kyne0328/rel-ai-chatgpt-web-harness');
  assert.deepEqual(electronLockRoot.dependencies || {}, electronPackage.dependencies || {}, 'Electron runtime dependencies must stay synchronized with the lockfile');
  assert.deepEqual(electronLockRoot.devDependencies || {}, electronPackage.devDependencies || {}, 'Electron development dependencies must stay synchronized with the lockfile');
  assert.equal(rootPackage.allowScripts?.['node-pty@1.1.0'], true, 'root installs must explicitly approve the pinned node-pty native build under npm 12');
  assert.equal(electronPackage.allowScripts?.['node-pty@1.1.0'], true, 'Electron installs must explicitly approve the pinned node-pty native build under npm 12');
  assert.match(String(rootPackage.scripts.check || ''), /verify:node-pty[\s\S]*verify:generated/, 'the static parent gate must verify the native PTY runtime before generated assets');
  assert.match(String(rootPackage.scripts['test:all'] || ''), /npm run check[\s\S]*npm run test:security[\s\S]*npm run test:electron[\s\S]*npm run test:integration[\s\S]*npm run test:unit/, 'the aggregate source gate must preserve static, security, Electron, integration, and everyday regression parents');
  assert.match(String(rootPackage.scripts['test:pty'] || ''), /node test\/process-pty-unit\.mjs/, 'one named gate owns cross-platform managed PTY coverage');
  assert.match(String(rootPackage.scripts['test:all'] || ''), /npm run test:pty/, 'the default source aggregate must retain PTY coverage on every platform');
  assert.match(String(rootPackage.scripts['test:integration'] || ''), /run-repository-intelligence-tests\.mjs/, 'the integration parent must preserve Repository Intelligence coverage');
  assert.match(String(rootPackage.scripts['test:release'] || ''), /test:all[\s\S]*release-workflow-smoke\.mjs[\s\S]*audit:production[\s\S]*audit:packaging/, 'the release source parent must preserve source, workflow, and dependency audit gates');
  assert.match(String(rootPackage.scripts.check || ''), /knip:production/, 'the release source parent must retain production reachability through test:all -> check');
  assert.doesNotMatch(String(rootPackage.scripts['test:release'] || ''), /release:check/, 'finalized release metadata belongs to the dedicated preflight gate and must not be rerun by the source release parent');
  assert.deepEqual(
    electronPackage.build.extraResources.find(resource => resource.to === 'src')?.filter,
    ['**/*'],
    'Electron packaging must include the complete canonical source tree, including CSS, MJS, HTML, and platform helpers'
  );
  const packagedNodeModules = electronPackage.build.extraResources.find(resource => resource.to === 'node_modules')?.filter || [];
  assert.ok(packagedNodeModules.includes('jose/**'), 'Electron packaging must include jose because @midscene/core imports it when initializing Computer Control');
  assert.ok(packagedNodeModules.includes('yallist/**'), 'Electron packaging must include yallist because the bundled semver dependency resolves it through lru-cache at runtime');
  assert.ok(packagedNodeModules.includes('yauzl/**'), 'Electron packaging must include yauzl because the packaged extension tool-bundle runtime extracts ZIP archives');
  assert.ok(packagedNodeModules.includes('pend/**'), 'Electron packaging must include pend because the bundled yauzl runtime requires it');
  assert.ok(rootPackage.dependencies?.yauzl, 'yauzl must remain a production dependency because the packaged extension runtime uses it');
  assert.equal(rootPackage.devDependencies?.yauzl, undefined, 'yauzl must not be listed as a development-only dependency');
  assert.ok((rootPackage.bundleDependencies || []).includes('yauzl'), 'yauzl must remain bundled so packaged installs resolve the extension runtime');

  for (const name of ['electron:build', 'electron:build:linux', 'electron:build:mac', 'electron:dist', 'electron:dist:linux', 'electron:dist:mac']) {
    assert.match(String(rootPackage.scripts[name] || ''), /scripts\/electron-package\.mjs/, `${name} must use the shared cross-platform packager`);
  }
  for (const name of ['electron:size', 'electron:size:windows', 'electron:size:linux']) {
    const command = String(rootPackage.scripts[name] || '');
    assert.match(command, /scripts\/electron-package-size\.mjs/, `${name} must keep package-size reporting available`);
    assert.doesNotMatch(command, /--strict\b/, `${name} must not turn ordinary measured growth into a release blocker`);
  }
  assert.equal(rootPackage.scripts['test:installed'], undefined);
  assert.match(String(rootPackage.scripts['release:check'] || ''), /verify:generated[\s\S]*release-check\.mjs/, 'release preflight must reject stale generated assets before packaging starts');
  assert.match(String(rootPackage.scripts['build:frontend'] || ''), /vite build[\s\S]*write-dashboard-generated-manifest\.mjs/, 'normal frontend builds must use Vite and record generated-asset integrity');
  assert.match(String(rootPackage.scripts['dev:frontend'] || ''), /\bvite\b/, 'frontend development must expose Vite HMR');
  assert.equal(rootPackage.scripts['build:css'], undefined, 'the obsolete standalone CSS generator must be removed');
  assert.equal(rootPackage.scripts['build:js'], undefined, 'the obsolete standalone JavaScript generator must be removed');

  const generatedCheck = fs.readFileSync(path.join(tmp, 'scripts', 'check-generated.mjs'), 'utf8');
  assert.match(generatedCheck, /verifyDashboardGeneratedState/, 'generated-asset verification must use the platform-independent source and output integrity manifest');
  assert.match(generatedCheck, /verifyGenerator\('generate-windows-process-job-native\.mjs'/, 'the generated gate must verify native artifacts without regeneration');
  const packageSource = fs.readFileSync(path.join(tmp, 'scripts', 'electron-package.mjs'), 'utf8');
  assert.match(packageSource, /const archiveTargets = options\.appImageOnly \? \['AppImage'\] : \['AppImage', 'deb'\];\s*for \(const archiveTarget of archiveTargets\) \{[\s\S]*?await stageLinuxUpdaterConfig\([\s\S]*?deb: archiveTarget === 'deb'[\s\S]*?runNode\('Linux artifact packaging'[\s\S]*?spec\.builderFlag, archiveTarget,[\s\S]*?verifyConfig\(\);/,
    'only the stock dual build may select DebUpdater, after the synchronous AppImage packaging step');
  assert.match(packageSource, /appImageOnly && fs\.readdirSync\(artifactOutput\)\.some\(isDebArtifact\)/,
    'the wrapper must fail closed on an accidental Electron DEB output');
  const nativeGuard = packageSource.indexOf("runNode('Windows process-controller integrity'");
  const cleanup = packageSource.indexOf("runNode('unpacked output cleanup'");
  assert.ok(nativeGuard >= 0 && nativeGuard < cleanup, 'native integrity must precede package output cleanup');
  assert.match(packageSource.slice(nativeGuard, cleanup), /\['--check'\]/);
  assert.doesNotMatch(generatedCheck, /mergeConfig|viteConfig|git\s+diff|runNpm/, 'generated-asset verification must not rebuild or repair tracked files before reporting staleness');

  assert.equal(electronPackage.build.electronUpdaterCompatibility, '>=2.16');
  assert.deepEqual(electronPackage.build.electronLanguages, ['en-US']);
  assert.deepEqual(electronPackage.build.win.target, ['nsis', 'portable']);
  assert.equal(electronPackage.build.win.icon, 'build/icon.png');
  assert.equal(electronPackage.build.nsis.publish, null, 'only Rust may create the Windows updater feed');
  assert.notEqual(electronPackage.build.nsis.differentialPackage, false, 'NSIS still produces the sibling differential map');
  const windowsPackaging = packageSource.slice(packageSource.indexOf('async function packageWindowsRelease('), packageSource.indexOf('async function packageLinuxRelease('));
  assert.match(windowsPackaging, /runExecutable\('Rust Windows archive builds', archiveOwner,[\s\S]*'--windows-archives', version, stagingRoot, process\.execPath, electronBuilder, \.\.\.builderArgs[\s\S]*await verifyWindowsFeedConsumer\(\{\s*directory: stagingRoot,[\s\S]*removeDirectory\(targetRoot\)[\s\S]*await promoteReleaseOutput\(/,
    'the ordinary Windows release must verify the Rust-assembled stage before cleanup or promotion');
  assert.doesNotMatch(windowsPackaging, /--windows-nsis|--windows-collect|nsis-output/,
    'Node may not select the private NSIS output or coordinate separate feed and collection jobs');
  assert.match(windowsPackaging, /await verifyWindowsFeedConsumer\([\s\S]*if \(options\.verifyWindowsArchives\)[\s\S]*'--verify-windows-archive-owner', archiveOwner[\s\S]*removeDirectory\(targetRoot\)/,
    'the explicit Stock verifier must exercise the same private archive binary before cleanup');
  assert.doesNotMatch(windowsPackaging, /Promise\.all\(|runNodeAsync\(|'nsis',|'portable',/,
    'no Windows JavaScript archive builder fallback');
  assert.doesNotMatch(windowsPackaging, /\bcollectArtifactFiles\(/, 'no Windows JS collection fallback');
  assert.match(windowsPackaging, /fs\.renameSync\(archiveOwner, executable\);\s*removeDirectory\(targetRoot\);[\s\S]*await promoteReleaseOutput\([\s\S]*windowsOwner: \{ executable, identity, archiveBytes \}[\s\S]*finally \{\s*removeDirectory\(ownerDirectory\);/,
    'reuse the checked Windows executable across target cleanup and release it even on refusal');
  const promotion = packageSource.slice(packageSource.indexOf('async function promoteReleaseOutput('),
    packageSource.indexOf('function removeObsoleteUnpackedBuilds('));
  assert.match(promotion, /await assertBuildSourceUnchanged\([\s\S]*current\.ino !== identity\.ino[\s\S]*archiveBytes\.equals\(fs\.readFileSync\(executable\)\)[\s\S]*invalidateDerivedReleaseEvidence\([\s\S]*removeObsoleteReleaseArtifacts\(/,
    'check the source and Rust owner before invalidating previous release evidence');
  assert.match(promotion, /if \(spec\.platform === 'win32'\) \{\s*runExecutable\('Rust Windows local dist artifacts', windowsOwner\.executable, \[\s*fs\.realpathSync\(stagingRoot\), version, '--windows-dist'\s*\]\);\s*\} else \{\s*for \(const entry of artifactEntries\) \{\s*promoteFile\(/,
    'only other platforms may use the old JavaScript file writer');
  assert.equal(promotion.match(/\bpromoteFile\(/g)?.length, 1, 'no second dist writer');
  assert.match(promotion, /assertSafeControllerOperation\([\s\S]*removeDirectory\(preferredUnpacked\);[\s\S]*'unpacked-builds', buildId[\s\S]*if \(spec\.platform === 'win32'\) \{\s*checkWindowsOwner\(\);\s*runExecutable\('Rust Windows current unpacked application', windowsOwner\.executable, \[\s*'--windows-current-unpacked', fs\.realpathSync\(stagingRoot\), path\.basename\(unpackedPath\)\s*\]\);\s*\} else \{[\s\S]*fs\.cpSync\(prepackaged, unpackedPath,[\s\S]*writeJsonAtomic\(path\.join\(destinationRoot, spec\.markerName\), marker\);/,
    'only the Rust owner can copy the Windows application and write its current record, including a locked-path fallback');
  assert.equal(promotion.match(/\bfs\.cpSync\(/g)?.length, 1, 'no second unpacked copy');
  assert.equal(promotion.match(/\bwriteJsonAtomic\(/g)?.length, 1, 'no second marker writer');
  assert.equal(electronPackage.build.nsis.installerIcon, 'build/installer-icon.ico');
  assert.equal(electronPackage.build.nsis.include, 'build/installer.nsh');
  assert.ok(electronPackage.build.files.includes('update-install-marker.js'), 'packaged desktop builds must include the update-install launch guard');
  assert.ok(electronPackage.build.files.includes('update-status-helper.js'), 'packaged desktop builds must include the detached update-status launcher');
  assert.ok(electronPackage.build.files.includes('build/update-status-helper.ps1'), 'packaged Windows builds must include the detached update-status UI');
  const installerIcon = fs.readFileSync(path.join(tmp, 'electron', electronPackage.build.nsis.installerIcon));
  assert.deepEqual([...installerIcon.subarray(0, 4)], [0, 0, 1, 0], 'the dedicated Windows installer icon must remain a valid ICO asset');
  const installerInclude = fs.readFileSync(path.join(tmp, 'electron', electronPackage.build.nsis.include), 'utf8');
  assert.doesNotMatch(installerInclude, /SpiderBanner::Show/, 'silent in-app Windows updates must not create SpiderBanner UI before electron-builder reaches its install section');
  assert.match(installerInclude, /customWelcomePage[\s\S]*Update Rel\.AI MCP[\s\S]*already installed[\s\S]*update the existing installation/, 'manual Windows installers must clearly present an existing installation as an update');
  assert.match(installerInclude, /customInstallMode[\s\S]*hasPerUserInstallation[\s\S]*isForceCurrentInstall[\s\S]*hasPerMachineInstallation[\s\S]*isForceMachineInstall/, 'manual Windows updates must keep the existing installation scope instead of presenting a fresh-install scope choice');
  assert.doesNotMatch(installerInclude, /^!macro customInstall\r?$/m, 'successful Windows file replacement must keep the marker until the replacement app finishes startup');
  assert.match(installerInclude, /\.onInstFailed[\s\S]*update-installing\.json/, 'failed Windows updates must clear the update-in-progress marker so the shortcut is not left blocked');
  const updateStatusHelper = fs.readFileSync(path.join(tmp, 'electron', 'build', 'update-status-helper.ps1'), 'utf8');
  assert.match(updateStatusHelper, /ProgressBarStyle\]::Marquee/, 'the detached update-status UI must show active indeterminate progress during replacement');
  assert.match(updateStatusHelper, /Elapsed:/, 'the detached update-status UI must show elapsed time for long updates');
  assert.match(updateStatusHelper, /RelAiMcpUpdateStatus/, 'the detached update-status UI must enforce one visible helper window at a time');
  assert.deepEqual(electronPackage.build.linux.target, ['AppImage', 'deb']);
  assert.equal(electronPackage.build.linux.publish, null, 'only Rust may create the Linux client updater identity');
  assert.match(packageSource, /await stageLinuxUpdaterConfig\(\{ appDirectory: unpackedDirectory/);
  assert.equal(electronPackage.build.appImage.publish, null, 'only Rust may create the Linux updater feed');
  assert.equal(electronPackage.build.deb.publish, null, 'the stock test DEB must not produce a second feed');
  assert.equal(electronPackage.build.publish[0].provider, 'github', 'the existing installed updater must retain GitHub');
  const linuxPackaging = packageSource.slice(packageSource.indexOf('async function packageLinuxRelease('),
    packageSource.indexOf('async function packageMacRelease('));
  assert.match(linuxPackaging, /const systemGitProbe = buildSystemGitProbe\([\s\S]*assertPrepackagedApp\(prepackaged, spec\);[\s\S]*runExecutable\('Rust Linux system Git probe staging', 'cargo'[\s\S]*'--locked', '--offline'[\s\S]*'relai-appimage-feed'[\s\S]*'--linux-system-git-probe', path\.resolve\(stagingRoot\), systemGitProbe\.sha256[\s\S]*assertPrepackagedApp\(prepackaged, spec, systemGitProbe\);[\s\S]*runNode\('Linux artifact packaging'/,
    'the ordinary Linux release must verify the Rust-staged probe before the first archive');
  assert.doesNotMatch(packageSource, /copySystemGitProbeResources|fs\.copyFileSync\(path\.join\(probeRoot/, 'no Node probe copy fallback');
  assert.match(linuxPackaging, /runNode\('Linux artifact packaging'[\s\S]*runExecutable\('Rust Linux updater feed', 'cargo'[\s\S]*'--locked', '--offline'[\s\S]*'relai-appimage-feed'[\s\S]*options\.appImageOnly \? \[\] : \['--include-deb'\][\s\S]*runExecutable\('Rust Linux private artifact collection', 'cargo'[\s\S]*'--locked', '--offline'[\s\S]*'--linux-collect', path\.resolve\(stagingRoot\), version[\s\S]*options\.appImageOnly \? \[\] : \['--include-deb'\][\s\S]*await verifyLinuxFeedConsumer\(\{\s+directory: stagingRoot[\s\S]*removeDirectory\([\s\S]*await promoteReleaseOutput\(/,
    'the ordinary package must verify the exact Rust-collected Linux feed before cleanup and promotion');
  assert.doesNotMatch(linuxPackaging, /collectArtifactFiles\(/, 'no Node Linux artifact collection fallback');
  assert.deepEqual(electronPackage.build.mac.target, ['dmg']);
  assert.equal(electronPackage.build.mac.identity, null);
  assert.match(electronPackage.build.dmg.artifactName, /\$\{version\}[\s\S]*\$\{arch\}[\s\S]*\$\{ext\}/);
  assert.equal(electronPackage.build.nsis.deleteAppDataOnUninstall, false);
  assert.equal(electronPackage.build.linux.maintainer, 'Kyne <Kyne0328@users.noreply.github.com>');
  assert.equal(electronPackage.build.linux.executableName, 'rel-ai-mcp');
  assert.match(electronPackage.build.appImage.artifactName, /\$\{version\}[\s\S]*\$\{ext\}/);
  assert.match(electronPackage.build.deb.artifactName, /\$\{version\}[\s\S]*\$\{ext\}/);
  assert.deepEqual(
    electronPackage.build.win.extraResources.find(resource => resource.to === 'bin/tunnel-client')?.filter,
    ['manifest.json', 'win32/**']
  );
  assert.deepEqual(
    electronPackage.build.linux.extraResources.find(resource => resource.to === 'bin/tunnel-client')?.filter,
    ['manifest.json', 'linux/**']
  );

  const wrapper = fs.readFileSync(path.join(tmp, 'scripts', 'electron-package.mjs'), 'utf8');
  assert.doesNotMatch(wrapper, /npmCommand|npxCommand|npm\.cmd|npx\.cmd|shell:\s*true/i, 'packaging must remain shell-free');
  assert.doesNotMatch(wrapper, /quitAndInstall|Setup.*\.exe|uninstall/i, 'build orchestration must not execute installer lifecycle behavior');
  assert.match(wrapper, /runNode\('UI contract generation', generateUiContracts\)[\s\S]*runNode\('dashboard Vite build', viteCli, \['build'\]\)[\s\S]*runNode\('dashboard generated manifest', writeDashboardGeneratedManifest\)/, 'packaging must use the canonical frontend generation sequence so release builds leave generated dashboard state current');
  assert.match(wrapper, /ensureTunnelClient\(platform, targetArch\)/, 'packaging must provision its pinned tunnel-client dependency');
  assert.match(wrapper, /ensureZoekt\(platform, targetArch\)/, 'packaging must provision its pinned Zoekt dependency');
  const staging = wrapper.slice(wrapper.indexOf('function stageWindowsApplication('), wrapper.indexOf('async function packageWindowsRelease('));
  assert.match(staging, /'build', '--release', '--locked', '--offline'[\s\S]*'relai-appimage-feed\.exe'[\s\S]*runExecutable\('Rust Windows unpacked staging', archiveOwner,[\s\S]*mode, stage, process\.execPath, electronBuilder, \.\.\.builderArgs/,
    'the normal Windows packaging owner must be built offline and directly supervise the builder');
  assert.match(wrapper, /if \(platform === 'win32'\) \{\s*stageWindowsApplication\('--windows-unpacked-stage', targetDirectory,[^}]+\} else \{\s*const build = \(\) => runNode\(/,
    'only non-Windows unpacked staging may start the builder from Node');
  assert.match(wrapper, /if \(platform === 'linux'\) \{\s*stageUpdaterVersionOwner\(path\.join\(target, platformSpec\.unpackedDirectory\), platformSpec, build\);/,
    'the Linux build check must stage the same Rust updater version owner as the release');
  assert.match(linuxPackaging, /stageUpdaterVersionOwner\(prepackaged, spec,[\s\S]*runNode\('Electron Linux release staging',[\s\S]*runNode\('Linux artifact packaging',[\s\S]*verifyConfig\(\);\s*\/\/[^\n]+\n\s*assertUpdaterVersionOwner\(prepackaged, spec, updaterOwner\);/,
    'both stock Linux archive outputs must consume and retain the verified Rust updater owner in the shared ASAR');
  assert.match(windowsPackaging, /stageWindowsApplication\('--windows-release-stage', stagingRoot,[\s\S]*assertPrepackagedApp\(prepackaged, spec\);/,
    'the Windows release must stage through the Rust owner before checking the shared application');
  assert.doesNotMatch(windowsPackaging + staging, /runNode\([^;]*,\s*electronBuilder\s*,|runExecutable\([^;]*,\s*process\.execPath\s*,\s*\[/,
    'no direct Windows builder fallback');
  const windowsBuilder = fs.readFileSync(path.join(tmp, 'crates', 'relai-appimage-feed', 'src', 'windows_archives.rs'), 'utf8');
  assert.match(windowsBuilder, /supervise\(\s*node,\s*\[\s*\("NSIS"[\s\S]*\("portable"[\s\S]*\)\?;[\s\S]*"nsis-output"[\s\S]*generate\(&output, &version, &Target::WindowsNsis\)\?;\s*nsis::collect\(stage, &version\)\?;/,
    'the same owner must finish both builders before generating and collecting the feed');
  assert.match(windowsBuilder, /"--win"[\s\S]*"--dir"[\s\S]*"--config\.npmRebuild=false"[\s\S]*"--publish"[\s\S]*"never"/,
    'both ordinary Windows staging paths must reuse the pinned node-pty prebuild without publishing');
  assert.match(wrapper, /codesign'[\s\S]*'--force'[\s\S]*'--deep'[\s\S]*'--sign'[\s\S]*'-'/,
    'macOS release packaging must apply an explicit ad-hoc signature before DMG creation');
  assert.match(wrapper, /codesign'[\s\S]*'--verify'[\s\S]*'--deep'[\s\S]*'--strict'[\s\S]*'--verbose=2'/,
    'macOS release packaging must structurally verify the ad-hoc signed app');
  assert.match(wrapper, /'--prepackaged',\s*appBundle/,
    'macOS DMG packaging must pass electron-builder the .app bundle itself, not its parent output directory');
}

function verifyWorkflowContracts() {
  const toolchain = fs.readFileSync(path.join(tmp, '.github', 'actions', 'work-history-toolchain', 'action.yml'), 'utf8');
  assert.match(toolchain, /if: runner\.os == 'Windows' \|\| runner\.os == 'Linux'\s+shell: bash\s+run: cargo \+1\.95\.0 fetch --locked --manifest-path crates\/relai-appimage-feed\/Cargo\.toml/,
    'Windows and Linux must warm the locked feed crate before offline desktop staging');
  const ciWorkflow = fs.readFileSync(path.join(tmp, '.github', 'workflows', 'ci.yml'), 'utf8');
  const stockWorkflow = fs.readFileSync(path.join(tmp, '.github', 'workflows', 'rust-port-stock-package.yml'), 'utf8');
  const workflow = fs.readFileSync(path.join(tmp, '.github', 'workflows', 'release.yml'), 'utf8');
  const candidateMacWorkflow = fs.readFileSync(path.join(tmp, '.github', 'workflows', 'rust-native-desktop-macos-package.yml'), 'utf8');
  const promotionWorkflow = fs.readFileSync(path.join(tmp, '.github', 'workflows', 'promote-release.yml'), 'utf8');
  assert.match(ciWorkflow, /^on:\s*\n\s+push:\s*\n\s+branches:\s*\n\s+- main\s*\n\s+pull_request:/m,
    'normal CI must avoid duplicate push and pull-request runs for the same feature branch');
  const stockPush = stockWorkflow.match(/^ +push:\r?\n(?: .*\r?\n)*/m)?.[0] ?? '';
  assert.match(stockPush, /^ +paths:\r?\n[\s\S]*^ +- ['"]?test\/browser-runtime-local-fixture\.mjs['"]?\s*$/m,
    'fixture-only pushes must trigger the rust-port Stock CI browser gate');
  assert.match(workflow, /^on:\s*\n\s+workflow_dispatch:/m,
    'publishing candidates must be an explicit action rather than a side effect of routine pushes');
  assert.match(candidateMacWorkflow, /RELAI_BUILD_MACOS_RELEASE_INPUT=1 RELAI_MACOS_PUBLIC_STOCK_REPLACEMENT=1/,
    'the hosted candidate replacement gate must consume the pinned public macOS stock archive');
  assert.match(candidateMacWorkflow, /permissions:\s+contents: read\s+jobs:/);
  assert.doesNotMatch(candidateMacWorkflow, /--output-dmg|actions\/upload-artifact|contents:\s*write/,
    'the candidate must not export a private DMG or inventory');
  for (const source of [
    'scripts/native-macos-dmg-sbom.py', 'test/native-macos-dmg-sbom-unit.py',
    'crates/relai-appimage-feed/src/mac_dmg.rs', 'crates/relai-appimage-feed/src/mac_dmg/stage.rs'
  ]) {
    assert.ok(candidateMacWorkflow.includes("      - '" + source + "'\n"));
    assert.ok(candidateMacWorkflow.includes('            ' + source + '\n'));
  }
  const installedReleaseValidator = fs.readFileSync(path.join(tmp, 'scripts', 'validate-installed-release.mjs'), 'utf8');
  const prepareReleaseAssets = fs.readFileSync(path.join(tmp, 'scripts', 'prepare-release-assets.mjs'), 'utf8');
  assert.match(prepareReleaseAssets, /names\.macMetadata/, 'release preparation must publish latest-mac.yml');
  assert.match(prepareReleaseAssets, /verification:\s*\{\s*windows:\s*windowsVerification,\s*linux:\s*linuxVerification,\s*mac:\s*macVerification\s*\}/, 'release preparation must verify macOS updater metadata before publishing');
  assert.match(installedReleaseValidator, /\['--updated', '\/S'\]/, 'Windows release validation must exercise the updater-specific silent upgrade path');
  const windowsCiStart = ciWorkflow.indexOf('packaged-windows:');
  const windowsCiEnd = ciWorkflow.indexOf('\n  packaged-linux:', windowsCiStart);
  const windowsCi = ciWorkflow.slice(windowsCiStart, windowsCiEnd);
  const linuxCiStart = ciWorkflow.indexOf('packaged-linux:');
  const linuxCi = ciWorkflow.slice(linuxCiStart);
  const sharedCiSourceGateIndex = ciWorkflow.indexOf('npm run test:all');
  const windowsPackageIndex = windowsCi.indexOf('npm run electron:build:windows');
  const linuxPackageIndex = linuxCi.indexOf('npm run electron:dist:linux');
  const linuxSizeIndex = linuxCi.indexOf('npm run electron:size:linux');
  const releaseGateStart = workflow.indexOf('release-gate:');
  const windowsReleaseStart = workflow.indexOf('\n  windows:', releaseGateStart);
  const linuxReleaseStart = workflow.indexOf('\n  linux:', windowsReleaseStart);
  const debReleaseStart = workflow.indexOf('\n  linux-deb:', linuxReleaseStart);
  const macReleaseStart = workflow.indexOf('\n  mac:', debReleaseStart);
  const releaseGate = workflow.slice(releaseGateStart, windowsReleaseStart);
  const sharedCiSourceGate = ciWorkflow.slice(ciWorkflow.indexOf('  test:'), ciWorkflow.indexOf('\n  packaged-windows:'));
  for (const [name, sourceGate] of [['CI', sharedCiSourceGate], ['release', releaseGate]]) {
    const baselineFetch = 'git fetch --no-tags --depth=1 origin refs/tags/1.1.3:refs/tags/1.1.3';
    assert.ok(sourceGate.includes(baselineFetch), `${name} source gate must fetch the actual 1.1.3 database compatibility baseline`);
    assert.ok(sourceGate.indexOf(baselineFetch) < sourceGate.indexOf('npm run test:'), `${name} must make the legacy tag available before migration tests`);
  }
  const windowsRelease = workflow.slice(windowsReleaseStart, linuxReleaseStart);
  const linuxRelease = workflow.slice(linuxReleaseStart, debReleaseStart);
  const debRelease = workflow.slice(debReleaseStart, macReleaseStart);
  const debValidationStart = workflow.indexOf('\n  linux-install-upgrade:');
  const publishStart = workflow.indexOf('\n  publish:', debValidationStart);
  const debValidation = workflow.slice(debValidationStart, publishStart);
  const publication = workflow.slice(publishStart);
  const macRelease = workflow.slice(macReleaseStart, workflow.indexOf('\n  windows-install-upgrade:', macReleaseStart));
  const releaseSourceGateIndex = releaseGate.indexOf('npm run test:release');
  const windowsBuildIndex = windowsRelease.indexOf('npm run electron:dist:windows');

  assert.ok(windowsCiStart >= 0 && windowsCiEnd > windowsCiStart, 'normal CI must keep a dedicated Windows packaging job');
  assert.ok(sharedCiSourceGateIndex >= 0 && sharedCiSourceGateIndex < windowsCiStart, 'normal CI must validate shared source once before platform packaging');
  assert.match(windowsCi, /needs:\s+test/, 'Windows packaging must wait for the shared CI gate');
  assert.doesNotMatch(windowsCi, /npm run test:all/, 'Windows packaging must not rerun the cross-platform source suite');
  assert.ok(windowsPackageIndex >= 0, 'normal Windows CI must keep packaging after its platform checks');
  assert.match(windowsCi, /if: github\.ref == 'refs\/heads\/rust-port'[\s\S]*npm run electron:dist:windows -- --verify-windows-archive-owner[\s\S]*node scripts\/verify-updater-artifacts\.mjs --platform win32 --dir dist[\s\S]*Resolve current unpacked application/,
    'the rust-port Windows gate must prove the normal NSIS feed and retain its unpacked checks');
  assert.doesNotMatch(windowsRelease, /--verify-windows-archive-owner/, 'the disposable fixture belongs only to Stock');
  assert.doesNotMatch(ciWorkflow, /benchmark:mutation-accounting:strict/,
    'CI must not enforce machine-dependent mutation accounting latency on shared runners');
  assert.doesNotMatch(workflow, /benchmark:mutation-accounting:strict/,
    'release builds must not enforce machine-dependent mutation accounting latency on shared runners');
  for (const [name, platformGate] of [['normal CI', windowsCi], ['release', windowsRelease]]) {
    assert.match(platformGate, /runs-on: windows-latest/);
    assert.match(platformGate, /uses: \.\/\.github\/actions\/work-history-toolchain[\s\S]*npm run electron:dist:windows/,
      name + ' must fetch the Rust feed dependencies before building the ordinary Windows installer');
    assert.match(platformGate, /pwsh -NoLogo -NoProfile -NonInteractive -File test\/windows-bookkeeping-ownership-runner\.ps1\s+if \(\$LASTEXITCODE -ne 0\) \{ exit \$LASTEXITCODE \}/,
      `${name} must execute the native Windows bookkeeping regression and propagate its failure`);
    assert.match(platformGate, /node test\/windows-process-job-native-unit\.mjs\s+if \(\$LASTEXITCODE -ne 0\) \{ exit \$LASTEXITCODE \}/,
      `${name} must verify native owned-process lifetime and propagate its failure`);
    assert.match(platformGate, /node test\/windows-process-job-native-unit\.mjs --companion\s+if \(\$LASTEXITCODE -ne 0\) \{ exit \$LASTEXITCODE \}/,
      `${name} must verify the shipped native companion and propagate failure`);
    assert.match(platformGate, /npm run test:pty\s+if \(\$LASTEXITCODE -ne 0\) \{ exit \$LASTEXITCODE \}/,
      `${name} must exercise the real managed Windows PTY adapter`);
    assert.match(platformGate, /\$env:RELAI_NATIVE_APP_CAPTURE_FIXTURE = '1'[\s\S]*node test\/computer-app-capture-native\.mjs\s+if \(\$LASTEXITCODE -ne 0\) \{ exit \$LASTEXITCODE \}/,
      `${name} must opt into synthetic-only native app-pixel acceptance and propagate failure`);
    assert.match(platformGate, /\$env:RELAI_NATIVE_WGC_FIXTURE = '1'[\s\S]*node test\/computer-wgc-native\.mjs\s+if \(\$LASTEXITCODE -ne 0\) \{ exit \$LASTEXITCODE \}/,
      `${name} must run explicit-window WGC acceptance and propagate failure`);
  }
  assert.match(windowsCi, /node test\/process-cancellation-unit\.mjs/, 'normal Windows CI must exercise process-tree cancellation on Windows');
  assert.match(windowsCi, /node test\/process-output-pipe-stall-unit\.mjs/, 'normal Windows CI must exercise descendant output-pipe shutdown on Windows');
  assert.ok(linuxCiStart >= 0, 'normal CI must keep a dedicated Linux packaging job');
  assert.match(linuxCi, /needs:\s+test/, 'Linux packaging must wait for the same shared CI gate');
  assert.ok(linuxPackageIndex >= 0, 'normal Linux CI must build the release artifacts used by the package-size gate');
  assert.ok(linuxSizeIndex > linuxPackageIndex, 'normal Linux CI must enforce the release package-size guard after packaging');
  assert.ok(releaseGateStart >= 0 && windowsReleaseStart > releaseGateStart, 'release workflow must have one shared gate before platform builders');
  assert.match(releaseGate, /runs-on: ubuntu-latest/);
  assert.ok(releaseSourceGateIndex >= 0, 'shared release gate must run the complete release source suite');
  for (const automatedWorkflow of [releaseGate, linuxRelease, linuxCi]) {
    assert.doesNotMatch(automatedWorkflow, /benchmark:mcp-startup|smoke-linux-desktop\.sh/,
      'host-specific startup timing must not block CI or release');
  }
  assert.match(releaseGate, /benchmark:observability:strict/);
  assert.match(releaseGate, /npm run test:frontend/);
  assert.ok(windowsBuildIndex >= 0);
  assert.match(windowsRelease, /node test\/process-cancellation-unit\.mjs/, 'Windows release packaging must exercise process-tree cancellation on Windows');
  assert.match(windowsRelease, /node test\/process-output-pipe-stall-unit\.mjs/, 'Windows release packaging must exercise descendant output-pipe shutdown on Windows');
  const lockedMacFeed = 'cargo +1.95.0 fetch --locked --manifest-path crates/relai-appimage-feed/Cargo.toml';
  for (const [job, consumer] of [
    [macRelease, 'python3 test/native-macos-dmg-sbom-unit.py'],
    [candidateMacWorkflow, 'python3 scripts/verify-installed-native-desktop-macos.py package "$work"'],
    [candidateMacWorkflow, 'RELAI_BUILD_MACOS_RELEASE_INPUT=1 RELAI_MACOS_PUBLIC_STOCK_REPLACEMENT=1']
  ]) {
    assert.ok(job.indexOf(lockedMacFeed) >= 0 && job.indexOf(lockedMacFeed) < job.indexOf(consumer),
      'the Mac inventory consumer must have its locked producer ready before offline use');
  }
  assert.match(macRelease, /Build native desktop runtime and production executables/, 'macOS release packaging must build the native production desktop');
  assert.match(macRelease, /cargo [\s\S]*crates\/relai-desktop\/Cargo\.toml[\s\S]*custom-protocol/, 'macOS release packaging must build the native desktop Cargo target');
  assert.match(macRelease, /cargo [\s\S]*crates\/relai-mcp\/Cargo\.toml/, 'macOS release packaging must build the canonical native MCP Cargo target');
  assert.match(macRelease, /Package and verify native same-ID macOS DMG/, 'macOS release packaging must verify the native same-ID DMG');
  assert.match(macRelease, /verify-installed-native-desktop-macos\.py release-input[\s\S]*--output-dmg/, 'macOS release packaging must run the private stock-profile replacement proof before upload');
  assert.match(macRelease, /native-macos-dmg-sbom\.py[\s\S]*--dmg[\s\S]*--output[\s\S]*--arch/, 'macOS release packaging must emit an SBOM bound to the sealed native DMG');
  assert.match(macRelease, /\.sbom\.cdx\.json/, 'macOS release packaging must upload the arch-specific native SBOM receipt');
  for (const arch of ['x64', 'arm64']) {
    assert.ok(macRelease.includes(arch + '_sbom_sha256: ${{ steps.mac-sbom.outputs.' + arch + '_sbom_sha256 }}'));
    assert.ok(publication.includes('MAC_' + arch.toUpperCase() + '_SBOM_SHA256: ${{ needs.mac.outputs.' + arch + '_sbom_sha256 }}'));
  }
  assert.match(macRelease, /id: mac-sbom[\s\S]*sbom_sha256=\$\{verified##\* sbomSha256=\}[\s\S]*%s_sbom_sha256=%s[\s\S]*GITHUB_OUTPUT/);
  assert.match(publication, /--verify-receipt-only[\s\S]*MAC_X64_SBOM_SHA256[\s\S]*MAC_ARM64_SBOM_SHA256[\s\S]*sbomSha256=\$expected[\s\S]*exit 1[\s\S]*npm run prepare:release-assets/,
    'publication must enforce the digest returned from the measured macOS SBOM bytes for each architecture');
  assert.doesNotMatch(macRelease, /electron/i, 'macOS release packaging must not fall back to the Electron launcher');
  assert.doesNotMatch(windowsRelease, /npm run test:release|npm run test:frontend|benchmark:/, 'Windows release packaging must keep only platform-specific validation');
  for (const platformSection of [windowsRelease, linuxRelease, debRelease, macRelease]) {
    assert.match(platformSection, /- release-gate/, 'every platform release build must wait for the shared release gate');
  }
  assert.doesNotMatch(workflow, /Install gateway test dependencies|gateway\/package\.json/i, 'public release workflow must not depend on the private gateway workspace');
  assert.doesNotMatch(workflow, /scripts\/fetch-(?:tunnel-client|zoekt)/, 'platform workflows must let the shared packager provision pinned runtime binaries');
  assert.match(workflow, /preflight:[\s\S]*Verify release consistency[\s\S]*npm run release:check/, 'release preflight must run generated-asset and version consistency checks before platform packaging jobs');

  for (const pattern of [
    /workflow_dispatch:/,
    /preflight:/,
    /release-gate:/,
    /windows:/,
    /linux:/,
    /mac:/,
    /publish:/,
    /needs:\s+preflight/,
    /needs:[\s\S]*- windows[\s\S]*- linux/,
    /publish=true/,
    /publish=false/,
    /recover_draft/,
    /release-response\.json[^\n]*\.draft|\.draft === true/,
    /Existing release \$VERSION targets \$release_target, not current release commit \$GITHUB_SHA/,
    /GitHub API returned HTTP \$http_status/,
    /curl --silent --show-error/,
    /npm run electron:dist:windows/,
    /npm run electron:dist:linux/,
    /runs-on: \$\{\{ matrix\.runner \}\}/,
    /arch: x64/,
    /arch: arm64/,
    /Build native desktop runtime and production executables/,
    /RELAI_BUILD_MACOS_RELEASE_INPUT:\s*'1'/,
    /EXPECTED_MACHINE:\s*\$\{\{ matrix\.machine \}\}/,
    /rust_host: x86_64-apple-darwin/,
    /rust_host: aarch64-apple-darwin/,
    /verify-installed-native-desktop-macos\.py release-input/,
    /--output-dmg/,
    /REL_AI_TARGET_ARCH: \$\{\{ matrix\.arch \}\}/,
    /npm run verify:packaged -- --platform win32/,
    /npm run verify:packaged -- --platform linux/,
    /verify-packaged-computer-runtime\.mjs --platform win32/,
    /verify-packaged-computer-runtime\.mjs --platform linux/,
    /Smoke-test native Windows dashboard chrome[\s\S]*npm run test:custom-chrome-browser/,
    /npm run verify:fuses -- --platform win32/,
    /npm run verify:fuses -- --platform linux/,
    /release-artifacts\.mjs --platform win32 --github-output paths/,
    /release-artifacts\.mjs --platform darwin --arch '[^']+' --github-output paths/,
    /path: \$\{\{ steps\.release-artifacts\.outputs\.paths \}\}/,
    /windows-install-upgrade:/,
    /linux-install-upgrade:/,
    /validate-installed-release\.mjs/,
    /REL_AI_RELEASE_INSTALL_TEST:\s*'1'/,
    /REL_AI_INSTALLER_TEST_ISOLATED:\s*'1'/,
    /REL_AI_ALLOW_PRODUCTION_INSTALLER_TEST:\s*'1'/,
    /npm run electron:size:windows/,
    /npm run electron:size:linux/,
    /actions\/download-artifact@/,
    /merge-multiple: true/,
    /npm run prepare:release-assets/,
    /release-assets\.txt/,
    /SHA256SUMS\.txt/,
    /gh release upload "\$VERSION" "\$\{assets\[@\]\}" --repo "\$GITHUB_REPOSITORY" --clobber/,
    /release edit "\$VERSION"[\s\S]*--draft=false[\s\S]*--prerelease/,
    /actions\/attest-build-provenance@/,
    /actions\/attest-sbom@/,
    /dist\/\*\.deb/,
    /dist\/\*\.dmg/,
    /CSC_IDENTITY_AUTO_DISCOVERY:\s*'false'/,
    /System Settings → Privacy & Security → Open Anyway/,
    /npm run test:frontend/,
    /npm run test:release/
  ]) assert.match(workflow, pattern);

  assert.doesNotMatch(workflow, /test:installed|REL_AI_SMOKE_INSTALLER|release-evidence-check|uninstall/i);
  assert.doesNotMatch(workflow, /electron-size-report(?:-linux)?\.json/, 'package-size budgets must be checked without generating disposable release report files');
  assert.doesNotMatch(workflow, /run:\s*npm run verify:color-tokens/, 'platform packaging jobs must rely on the shared packager color-token check instead of pre-running it');
  assert.doesNotMatch(workflow, /run:\s*node scripts\/verify-tunnel-client\.mjs/, 'platform release orchestration must rely on the shared packager provenance verification instead of rerunning it directly');
  assert.doesNotMatch(workflow, /status[^\n]*-ne 124|timeout --signal=TERM[^\n]*xvfb-run/, 'Linux smoke validation must not treat forced timeout as a successful shutdown.');
  const macVerifier = fs.readFileSync(path.join(tmp, 'scripts', 'verify-macos-release.mjs'), 'utf8');
  for (const pattern of [
    /hdiutil'[\s\S]*'verify'/,
    /hdiutil'[\s\S]*'attach'/,
    /codesign'[\s\S]*'--verify'[\s\S]*'--deep'[\s\S]*'--strict'[\s\S]*'--verbose=2'/,
    /Signature=adhoc/,
    /compareFrameworkSymlinks/,
    /packaged-connector-acceptance\.mjs/,
    /verify-packaged-wrapper\.mjs/,
    /verify-fuses\.mjs/
  ]) assert.match(macVerifier, pattern);
  const nativeMacVerifier = fs.readFileSync(path.join(tmp, 'scripts', 'verify-installed-native-desktop-macos.py'), 'utf8');
  for (const pattern of [
    /STOCK_DMG_SHA/,
    /PUBLIC_MAC_VERSION = "1\.3\.0"/,
    /PUBLIC_MAC_METADATA_SHA/,
    /install_public_latest_mac_fixture/,
    /dmg = work \/ f"public-\{dmg_name\}"/,
    /RELAI_MACOS_PUBLIC_STOCK_REPLACEMENT/,
    /profile=private same-id no-launch electron-legacy/,
    /install_mac_stock_fixture/,
    /run\("\/usr\/bin\/lipo", executable, "-verify_arch", platform\.machine\(\)\)/,
    /hdiutil/,
    /codesign/,
    /verify_release_seal/,
    /service_expected_files/,
    /verify_installed_mcp/,
    /CFBundleIdentifier.*com\.relai\.mcp/,
    /CFBundleShortVersionString/,
    /tunnelProvider.*openai-secure-mcp/,
    /RELAI_MACOS_INSTALLED_NATIVE_UI=healthy/,
    /RELAI_MACOS_PRIVATE_BUNDLE_REPLACEMENT=/,
    /same-bundle-id/,
    /no-electron-in-active-bundle/
  ]) assert.match(nativeMacVerifier, pattern);
  assert.match(nativeMacVerifier,
    /candidate_workflow[\s\S]*rust-native-desktop-macos-package\.yml@refs\/heads\/rust-port[\s\S]*candidate_gate = os\.environ\.get\("GITHUB_EVENT_NAME"\) == "push" and workflow_ref == candidate_workflow[\s\S]*ordinary_release = \([\s\S]*workflow_ref in \(release_workflow, release_workflow_main\)[\s\S]*"relai-native-macos-package-target" if candidate_gate[\s\S]*"relai-native-macos-release-target"/,
    'native Mac Cargo target selection must be bound to the exact candidate or ordinary release caller');
  assert.doesNotMatch(nativeMacVerifier, /run\("\/usr\/bin\/lipo", "-verify_arch", platform\.machine\(\), executable\)/,
    'macOS stock Mach-O verification must pass the input file before lipo -verify_arch architectures');
  assert.match(nativeMacVerifier, /require\(\(args\.output_dmg is None\) == candidate_gate/);
  assert.match(nativeMacVerifier,
    /image_sha = sha\(private \/ receipt\[0\]\) if candidate_gate else None[\s\S]*installed_smoke\(private[\s\S]*if candidate_gate:\s+[\s\S]*image = private \/ receipt\[0\][\s\S]*sbom = image\.with_suffix\("\.sbom\.cdx\.json"\)[\s\S]*"scripts\/native-macos-dmg-sbom\.py"[\s\S]*"--dmg", image, "--output", sbom[\s\S]*verified\.stdout == marker[\s\S]*sha\(image\) == image_sha[\s\S]*sbom\.stat\(\)\.st_mode & 0o077 == 0[\s\S]*if args\.output_dmg is not None:/,
    'the push gate must bind the ordinary Rust receipt to the same installed private image before cleanup');
  const nativeMacDriver = fs.readFileSync(path.join(tmp, 'scripts/native-macos-dmg-sbom.py'), 'utf8');
  const nativeMacSbom = fs.readFileSync(path.join(tmp, 'crates/relai-appimage-feed/src/mac_dmg.rs'), 'utf8');
  const nativeMacOwner = fs.readFileSync(path.join(tmp, 'crates/relai-appimage-feed/src/main.rs'), 'utf8');
  const nativeMacStage = fs.readFileSync(path.join(tmp, 'crates/relai-appimage-feed/src/mac_dmg/stage.rs'), 'utf8');
  const macPackaging = nativeMacVerifier.slice(nativeMacVerifier.indexOf('def stage_native_inputs('),
    nativeMacVerifier.indexOf('def port_closed('));
  assert.match(macPackaging, /"--locked", "--offline"[\s\S]*"--mac-dmg-stage"[\s\S]*RELAI_MACOS_NATIVE_PAYLOAD_STAGED=rust/);
  assert.match(macPackaging, /stage_native_inputs\(work, exact_binary, exact_mcp, expected_sha, mcp_sha\)[\s\S]*stage_service\(app\)[\s\S]*inspect_app\(app, expected_sha[\s\S]*verify_release_seal\(app\)/);
  assert.doesNotMatch(macPackaging, /shutil\.copy/, 'the ordinary Mac payload must not retain a Python copy owner');
  assert.match(nativeMacOwner, /"--mac-dmg-stage"[\s\S]*mac_dmg::run/);
  assert.match(nativeMacSbom, /"--mac-dmg-stage"[\s\S]*stage::run/);
  assert.match(nativeMacStage, /O_EXCL[\s\S]*RELAI_MACOS_NATIVE_PAYLOAD_STAGED=rust/);
  for (const pattern of [
    /hdiutil/, /codesign/, /com\.relai\.mcp/, /plistlib\.loads/,
    /"--locked", "--offline"/, /crates\/relai-appimage-feed\/Cargo\.toml/,
    /_native\("--mac-dmg-sbom"/, /_native\("--verify-mac-dmg-sbom"/
  ]) assert.match(nativeMacDriver, pattern);
  assert.doesNotMatch(nativeMacDriver, /"bomFormat"|_bind_subject|file_component|json\.(?:dumps|loads)/,
    'the platform driver must not retain a second graph or publication owner');
  assert.match(nativeMacOwner, /"--mac-dmg-sbom"[\s\S]*"--verify-mac-dmg-sbom"[\s\S]*mac_dmg::run/);
  for (const pattern of [
    /CycloneDX/, /specVersion.*1\.6/, /aggregate.*incomplete/, /dmgSha256/,
    /inventoryComplete.*false/, /electronImports/, /RELAI_MACOS_NATIVE_SBOM_VERIFIED/
  ]) assert.match(nativeMacSbom, pattern);
  assert.doesNotMatch(nativeMacSbom, /name.*electron.*version/i, 'the native Mac SBOM must not invent an Electron component');
  assert.match(workflow, /publish:[\s\S]*needs:[\s\S]*- windows-install-upgrade[\s\S]*- linux-install-upgrade/,
    'publishing must wait for installed release lifecycle validation');
  assert.match(workflow, /release_draft[\s\S]*recover_draft=true[\s\S]*Recovering interrupted draft release/,
    'an interrupted draft release must remain recoverable instead of being mistaken for a completed publication');
  assert.match(workflow, /release edit[^\n]*--draft=false[^\n]*--prerelease/,
    'draft recovery must replace partial assets and publish the recovered release as a prerelease');
  assert.match(workflow, /release create[^\n]*--prerelease/,
    'new automated GitHub releases must start as prereleases until promoted');
  assert.match(promotionWorkflow, /workflow_dispatch:[\s\S]*version:/, 'stable promotion must be an explicit versioned manual action');
  assert.match(promotionWorkflow, /run:\s*node scripts\/promote-release\.mjs "\$VERSION"/, 'manual promotion must use the tested CLI');
  assert.doesNotMatch(promotionWorkflow, /\bgh\s+release\s+edit\b/, 'the workflow must not bypass the shared preflight');
  assert.ok(debReleaseStart > linuxReleaseStart && macReleaseStart > debReleaseStart,
    'the ordinary release must have a dedicated native Debian producer');
  assert.match(debRelease, /release-artifacts\.mjs --artifact linuxDeb --version "\$VERSION"/);
  assert.match(debRelease, /package-native-desktop-linux\.py --release[\s\S]*verify-linux-native-deb-upgrade\.py --inspect/);
  assert.match(debRelease, /name: linux-deb-release-\$\{\{ needs\.preflight\.outputs\.version \}\}/);
  assert.doesNotMatch(debRelease, /npm run electron:|working-directory: electron|electron\/node_modules/,
    'the native Debian producer must not build or load the Electron desktop');
  for (const section of [linuxRelease, linuxCi, debRelease]) {
    assert.match(section, /uses: \.\/\.github\/actions\/work-history-toolchain[\s\S]*npm run build:desktop-runtime/,
      'the pinned Linux staging producer must be available before the first desktop build');
  }
  for (const section of [linuxRelease, linuxCi]) {
    assert.match(section, /cargo \+1\.95\.0 fetch --locked --manifest-path crates\/relai-appimage-feed\/Cargo\.toml[\s\S]*npm run electron:dist:linux/);
  }
  assert.match(linuxRelease, /npm run electron:dist:linux -- --appimage-only/);
  assert.match(linuxRelease, /node scripts\/verify-updater-artifacts\.mjs --platform linux --dir dist/);
  assert.match(linuxRelease, /npm run electron:size:linux -- --appimage-only/,
    'the transitional AppImage must still verify its installed bundle and updater feed');
  assert.doesNotMatch(linuxRelease, /--artifact linuxDeb|--platform linux --github-output paths/,
    'the separate AppImage producer must not supply a competing Debian archive to publication');
  assert.match(debValidation, /needs:[\s\S]*- linux-deb[\s\S]*lifecycle: \[fresh, upgrade\]/);
  assert.match(debValidation, /apt-get install --yes --no-install-recommends xvfb xauth/);
  assert.match(debValidation, /name: linux-deb-release-\$\{\{ needs\.preflight\.outputs\.version \}\}/);
  assert.match(debValidation, /DEB_SHA256: \$\{\{ needs\.linux-deb\.outputs\.archive_sha256 \}\}/);
  assert.match(debValidation, /fresh\) mode\+=\(--fresh-install\)[\s\S]*verify-linux-native-deb-upgrade\.py/);
  assert.doesNotMatch(debValidation, /validate-installed-release\.mjs/,
    'the native DEB must run its own installed lifecycle, not the stock asar checks');
  assert.match(publication, /needs:[\s\S]*- linux-deb[\s\S]*- linux-install-upgrade/);
  assert.match(publication, /name: linux-deb-release-\$\{\{ needs\.preflight\.outputs\.version \}\}/);
  assert.match(publication, /DEB_SHA256: \$\{\{ needs\.linux-deb\.outputs\.archive_sha256 \}\}[\s\S]*sha256sum[\s\S]*npm run prepare:release-assets/,
    'publication must verify the exact DEB whose fresh install and upgrade passed');
  const legacySbom = publication.slice(publication.indexOf('Attest legacy release SBOM'),
    publication.indexOf('Attest the native Linux DEB SBOM'));
  const provenance = publication.slice(publication.indexOf('Attest release artifact provenance'),
    publication.indexOf('Attest legacy release SBOM'));
  const appImageSubjects = step => {
    const block = step.match(/^([ \t]+)subject-path: \|\r?\n((?:\1[ \t]+[^\n]*\n)+)/m);
    assert.ok(block, 'the attestation must list its exact release subjects');
    return block[2].split('\n').map(line => line.trim())
      .filter(line => /linux-appimage-receipts|\.AppImage|latest-linux\.yml/.test(line)).sort();
  };
  const image = '${{ steps.linux-appimage-receipts.outputs.appimage }}';
  const feed = '${{ steps.linux-appimage-receipts.outputs.feed }}';
  assert.deepEqual(appImageSubjects(provenance), [image, feed],
    'provenance must attest the verified Linux AppImage and updater feed, not a glob or literal path');
  assert.deepEqual(appImageSubjects(legacySbom), [image],
    'the legacy SBOM must attest the same verified AppImage without the feed');
  assert.match(legacySbom, /sbom-path: dist\/sbom\.cdx\.json/);
  assert.doesNotMatch(legacySbom, /\.deb/, 'the old Electron SBOM must not be attested against the native Debian package');
  assert.match(debRelease, /--sbom-out "\$deb\.cdx\.json"/);
  assert.match(publication, /DEB_SBOM_SHA256: \$\{\{ needs\.linux-deb\.outputs\.sbom_sha256 \}\}/);
  assert.match(publication, /Attest the native Linux DEB SBOM[\s\S]*subject-path: \$\{\{ needs\.linux-deb\.outputs\.archive_path \}\}[\s\S]*sbom-path: \$\{\{ needs\.linux-deb\.outputs\.archive_path \}\}\.cdx\.json/,
    'the native Debian SBOM must be bound to that exact release artifact');
  assert.doesNotMatch(workflow, /actions\/(?:checkout|setup-node|upload-artifact|download-artifact|attest-build-provenance|attest-sbom)@v\d+/);

  const fuseWrapper = fs.readFileSync(path.join(tmp, 'scripts', 'verify-fuses.mjs'), 'utf8');
  assert.match(fuseWrapper, /process\.argv\.slice\(2\)/);
  assert.match(fuseWrapper, /allowBuildCheck: true, platform/);
}

function verifyPromotionPreflight() {
  const names = releaseArtifactNames('1.2.3');
  assert.equal(names.linuxAppImage, 'Rel.AI-MCP-1.2.3-linux-x64.AppImage');
  assert.equal(names.linuxMetadata, 'latest-linux.yml');
  const requiredAssets = Object.values(names);
  const candidate = { tagName: '1.2.3', isDraft: false, isPrerelease: true,
    assets: requiredAssets.map(name => ({ name, state: 'uploaded', size: 12 })) };
  const scenarios = [
    { name: 'draft', candidate: { ...candidate, isDraft: true }, exitCode: 1, calls: ['view'] },
    { name: 'already stable', candidate: { ...candidate, isPrerelease: false }, exitCode: 1, calls: ['view'] },
    ...requiredAssets.map(missing => ({
      name: `missing ${missing}`,
      candidate: { ...candidate, assets: candidate.assets.filter(asset => asset.name !== missing) },
      exitCode: 1,
      calls: ['view']
    })),
    { name: 'wrong tag', candidate: { ...candidate, tagName: '1.2.2' }, exitCode: 1, calls: ['view'] },
    { name: 'empty upload', candidate: { ...candidate, assets: candidate.assets.map((a, i) => i ? a : { ...a, size: 0 }) }, exitCode: 1, calls: ['view'] },
    { name: 'incomplete upload', candidate: { ...candidate, assets: candidate.assets.map((a, i) => i ? a : { ...a, state: 'starter' }) }, exitCode: 1, calls: ['view'] },
    { name: 'all assets missing', candidate: { ...candidate, assets: [] }, exitCode: 1, calls: ['view'] },
    { name: 'invalid metadata JSON', body: '{', exitCode: 1, calls: ['view'] },
    { name: 'null metadata', body: 'null', exitCode: 1, calls: ['view'] },
    { name: 'inspection failure', candidate, viewStatus: 2, exitCode: 2, calls: ['view'] },
    { name: 'inspection launch error', candidate, viewError: true, exitCode: 1, calls: ['view'] },
    { name: 'complete candidate', candidate, version: 'v1.2.3', exitCode: 0, calls: ['view', 'edit'] },
    { name: 'edit failure', candidate, editStatus: 3, exitCode: 3, calls: ['view', 'edit'] },
    { name: 'edit launch error', candidate, editError: true, exitCode: 1, calls: ['view', 'edit'] },
    { name: 'invalid version', candidate, version: 'not-a-version', exitCode: 2, calls: [] }
  ];
  for (const scenario of scenarios) {
    // Run the actual CLI entry point in an isolated Node process. Every process-launch
    // method is intercepted before import, so no real GitHub CLI can run.
    const input = `
      import assert from 'node:assert/strict';
      import childProcess from 'node:child_process';
      import { syncBuiltinESMExports } from 'node:module';
      import { pathToFileURL } from 'node:url';
      const scenario = ${JSON.stringify(scenario)};
      const calls = [];
      childProcess.spawnSync = (file, args) => {
        assert.equal(file, process.platform === 'win32' ? 'gh.exe' : 'gh');
        assert.equal(args[0], 'release');
        assert.equal(args[2], '1.2.3');
        assert.equal(args[args.indexOf('--repo') + 1], 'fixture/relai-release');
        calls.push(args[1]);
        if (args[1] === 'view') return {
          status: scenario.viewStatus ?? 0,
          stdout: scenario.body ?? JSON.stringify(scenario.candidate),
          stderr: '',
          ...(scenario.viewError ? { error: new Error('synthetic view failure') } : {})
        };
        assert.equal(args[1], 'edit');
        assert.ok(args.includes('--prerelease=false'));
        assert.ok(args.includes('--latest'));
        return { status: scenario.editStatus ?? 0, ...(scenario.editError ? { error: new Error('synthetic edit failure') } : {}) };
      };
      for (const name of ['spawn', 'exec', 'execSync', 'execFile', 'execFileSync', 'fork']) {
        childProcess[name] = () => { throw new Error('Unexpected real process launch: ' + name); };
      }
      syncBuiltinESMExports();
      globalThis.fetch = () => { throw new Error('Unexpected network request'); };
      const exitSignal = new Error('intercepted CLI exit');
      let exitCode = 0;
      process.exit = code => { exitCode = code ?? 0; throw exitSignal; };
      const script = ${JSON.stringify(path.join(tmp, 'scripts', 'promote-release.mjs'))};
      process.argv = [process.execPath, script, scenario.version || '1.2.3'];
      try { await import(pathToFileURL(script).href); }
      catch (error) { if (error !== exitSignal) throw error; }
      console.log('PROMOTION_RESULT=' + JSON.stringify({ exitCode, calls }));
    `;
    const result = spawnSync(process.execPath, ['--input-type=module', '-'], {
      input,
      cwd: tmp,
      encoding: 'utf8',
      timeout: 30_000,
      env: {
        PATH: '',
        GITHUB_REPOSITORY: 'fixture/relai-release',
        ...(process.env.SystemRoot ? { SystemRoot: process.env.SystemRoot } : {})
      }
    });
    assert.equal(result.status, 0, `${scenario.name}: ${result.stderr || result.error?.message || result.stdout}`);
    const reportLine = result.stdout.split(/\r?\n/).find(line => line.startsWith('PROMOTION_RESULT='));
    assert.ok(reportLine, `${scenario.name}: the isolated CLI must report its result`);
    const report = JSON.parse(reportLine.slice('PROMOTION_RESULT='.length));
    assert.equal(report.exitCode, scenario.exitCode, `${scenario.name}: promotion must fail closed before editing invalid candidates`);
    assert.deepEqual(report.calls, scenario.calls, `${scenario.name}: only a verified candidate may reach the single edit call`);
  }
}

function verifyTunnelClientTamperDetection() {
  const seedPath = path.join(tmp, 'vendor', 'tunnel-client', 'win32', 'tunnel-client.exe');
  const original = fs.readFileSync(seedPath);
  const tamperedBytes = Buffer.from(original);
  tamperedBytes[0] = 1;
  fs.writeFileSync(seedPath, tamperedBytes);
  const tampered = runWithEnv('release-check.mjs', { REL_AI_TARGET_PLATFORM: 'win32' });
  assert.notEqual(tampered.status, 0);
  assert.match(`${tampered.stdout}\n${tampered.stderr}`, /bundled OpenAI tunnel-client SHA-256 for win32/i);

  fs.writeFileSync(seedPath, original);
  fs.rmSync(seedPath, { force: true });
  const missing = runWithEnv('release-check.mjs', { REL_AI_TARGET_PLATFORM: 'win32' });
  assert.notEqual(missing.status, 0);
  assert.match(`${missing.stdout}\n${missing.stderr}`, /bundled OpenAI tunnel-client is missing for win32/i);

  // A normal source consistency check must not require ignored build-time binaries.
  // Packaging supplies REL_AI_TARGET_PLATFORM and performs the strict artifact check.
  run('release-check.mjs');
}

function run(script, args = []) {
  const result = spawnSync(process.execPath, [path.join(tmp, 'scripts', script), ...args], {
    cwd: tmp,
    encoding: 'utf8',
    env: { ...process.env, REL_AI_RELEASE_ROOT: tmp }
  });
  if (result.status !== 0) {
    console.error(result.stdout);
    console.error(result.stderr);
  }
  assert.equal(result.status, 0, `${script} ${args.join(' ')} should pass`);
  return result;
}

function runWithEnv(script, env = {}, args = []) {
  return spawnSync(process.execPath, [path.join(tmp, 'scripts', script), ...args], {
    cwd: tmp,
    encoding: 'utf8',
    env: { ...process.env, REL_AI_RELEASE_ROOT: tmp, ...env }
  });
}

function readJson(relativePath) {
  return JSON.parse(fs.readFileSync(path.join(tmp, relativePath), 'utf8'));
}
