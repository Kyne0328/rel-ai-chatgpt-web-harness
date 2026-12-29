import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { assertSafeControllerOperation } from './active-controller-guard.mjs';
import { electronPlatformSpec, normalizeElectronArch, normalizeElectronPlatform } from './electron-platform.mjs';
import { invalidateDerivedReleaseEvidence, releaseArtifactNames } from './release-artifacts.mjs';
import { stageLinuxUpdaterConfig, stageWindowsUpdaterConfig } from './electron-updater-config.mjs';
import { verifyLinuxFeedConsumer, verifyWindowsFeedConsumer } from './verify-updater-artifacts.mjs';
import { buildRuntimeWasm } from './build-runtime-wasm.mjs';
import { buildDesktopBackend, verifyDesktopBackend } from './build-desktop-backend.mjs';
import {
  loadWindowsPeLibrary, stageWindowsBootstrap, stageWindowsPortableBootstrap,
  verifyWindowsBootstrapArchive, verifyWindowsPortableBootstrapArchive, withWindowsClipboardPin, verifyWindowsClipboardPin
} from './windows-bootstrap-package.mjs';
import {
  buildSystemGitProbe, SYSTEM_GIT_PROBE_BINARY_PATH, SYSTEM_GIT_PROBE_MANIFEST_PATH, verifySystemGitProbe
} from './build-system-git-probe.mjs';
import { assertInstalledElectronDependencies } from './electron-package-dependencies.mjs';
import { withStagedWindowsUpdaterVersion, verifyPackagedWindowsUpdaterVersion } from './packaged-windows-updater-version.mjs';
import { buildIdFromFingerprint, createBuildProvenance, normalizeBuildProvenance, readRepositoryBuildState } from '../src/buildProvenance.js';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const electronRoot = path.join(root, 'electron');
const systemGitProbeAssets = [SYSTEM_GIT_PROBE_BINARY_PATH, SYSTEM_GIT_PROBE_MANIFEST_PATH];
const electronManifest = JSON.parse(fs.readFileSync(path.join(electronRoot, 'package.json'), 'utf8'));
const electronLockfile = JSON.parse(fs.readFileSync(path.join(electronRoot, 'package-lock.json'), 'utf8'));
assertInstalledElectronDependencies({ electronRoot, manifest: electronManifest, lockfile: electronLockfile });
const RELEASE_ARCHIVE_COMPRESSION_LEVEL = '5';
const options = parseArgs(process.argv.slice(2));
const mode = options.mode;
if (!['unpacked', 'release'].includes(mode)) {
  throw new Error('Use --mode unpacked or --mode release.');
}

const platform = normalizeElectronPlatform(options.platform || 'win32');
if (options.verifyWindowsArchives && (mode !== 'release' || platform !== 'win32' || options.builderArgs.length)) {
  throw new Error('--verify-windows-archive-owner requires the ordinary Windows release with no builder overrides.');
}
if (options.windowsInstalledBootstrap && (!options.verifyWindowsArchives
    || process.env.GITHUB_REPOSITORY !== 'Kyne0328/rel-ai-chatgpt-web-harness'
    || process.env.GITHUB_REF !== 'refs/heads/rust-port')) {
  throw new Error('--windows-installed-bootstrap requires the guarded rust-port Windows installer build.');
}
if (options.appImageOnly && (mode !== 'release' || platform !== 'linux' || options.builderArgs.length)) {
  throw new Error('--appimage-only requires Linux release mode with no builder overrides.');
}
const targetArch = normalizeElectronArch(process.env.REL_AI_TARGET_ARCH || process.arch);
const platformSpec = electronPlatformSpec(platform, targetArch);
assertSupportedBuildHost(platformSpec, targetArch);
const target = mode === 'release' ? path.join(root, 'dist') : path.join(root, 'dist', 'build-check');
const safetyTargets = mode === 'release' ? releaseOutputSafetyTargets(target, platformSpec) : [target];
assertSafeControllerOperation({ operation: 'package', targetPaths: safetyTargets });
assertSafeBuilderArgs(options.builderArgs);
assertSystemGitProbeAbsent(root);

const generateColorTokens = path.join(root, 'scripts', 'generate-color-tokens.mjs');
const generateUiContracts = path.join(root, 'scripts', 'generate-ui-contracts.mjs');
const writeDashboardGeneratedManifest = path.join(root, 'scripts', 'write-dashboard-generated-manifest.mjs');
const fetchTunnelClient = path.join(root, 'scripts', 'fetch-tunnel-client.mjs');
const verifyTunnelClient = path.join(root, 'scripts', 'verify-tunnel-client.mjs');
const verifyZoekt = path.join(root, 'scripts', 'verify-zoekt-seed.mjs');
const viteCli = path.join(root, 'node_modules', 'vite', 'bin', 'vite.js');
const electronBuilderCli = packageBin(path.join(electronRoot, 'node_modules', 'electron-builder'), 'electron-builder');
const platformEnvironment = { ...process.env, REL_AI_TARGET_PLATFORM: platform, REL_AI_TARGET_ARCH: targetArch };

// Verify source-built native assets before any output cleanup or package generation.
runNode('Windows process-controller integrity', path.join(root, 'scripts', 'generate-windows-process-job-native.mjs'), ['--check']);

// The generated modules are part of the common bin/ resource tree on every target.
const builtWasmAssets = Object.values(buildRuntimeWasm('desktop', { rootDir: root }));
const desktopBackend = buildDesktopBackend({ rootDir: root });

if (mode === 'unpacked') {
  runNode('unpacked output cleanup', path.join(root, 'scripts', 'clean.mjs'), ['--electron']);
}
runNode('color-token generation', generateColorTokens);
runNode('UI contract generation', generateUiContracts);
runNode('dashboard Vite build', viteCli, ['build']);
runNode('dashboard generated manifest', writeDashboardGeneratedManifest);
ensureTunnelClient(platform, targetArch);
runNode('OpenAI tunnel-client verification', verifyTunnelClient, [], { env: { ...platformEnvironment, TUNNEL_CLIENT_PLATFORMS: platform, REL_AI_TARGET_ARCH: targetArch } });
ensureZoekt(platform, targetArch);
runNode('Zoekt seed verification', verifyZoekt, [], { env: platformEnvironment });

// Windows and Linux send only measured source state and the source version.
// Rust binds that measurement to the packaged manifest during afterPack.
const buildProvenance = platform === 'win32' || platform === 'linux'
  ? { version: readVersion(), ...await readRepositoryBuildState(root) }
  : await createBuildProvenance(root, { version: readVersion() });
const serializedBuildProvenance = JSON.stringify(buildProvenance);
platformEnvironment.REL_AI_BUILD_PROVENANCE = serializedBuildProvenance;
process.env.REL_AI_BUILD_PROVENANCE = serializedBuildProvenance;
console.log(`[electron-package] Build v${buildProvenance.version} (${buildIdFromFingerprint(buildProvenance.sourceFingerprint)})${buildProvenance.dirty ? ' with local changes' : ''}.`);

if (mode === 'unpacked') {
  const targetDirectory = platform === 'darwin' ? null : fs.mkdtempSync(path.join(os.tmpdir(),
    platform === 'win32' ? 'rel-ai-mcp-win-build-' : 'rel-ai-mcp-updater-'));
  if (platform === 'linux') platformEnvironment.REL_AI_LINUX_BUILD_TARGET = targetDirectory;
  try {
    if (platform === 'win32') {
      stageWindowsApplication('--windows-unpacked-stage', targetDirectory, targetDirectory,
        electronBuilderCli, options.builderArgs, platformEnvironment);
    } else {
      const build = () => runNode(`Electron ${platform} unpacked packaging`, electronBuilderCli, [
        platformSpec.builderFlag,
        ...architectureArgs(platformSpec),
        '--dir',
        '--config.npmRebuild=false',
        '--config.directories.output=../dist/build-check',
        '--publish', 'never',
        ...options.builderArgs
      ], { cwd: electronRoot, env: platformEnvironment });
      if (platform === 'linux') {
        stageUpdaterVersionOwner(path.join(target, platformSpec.unpackedDirectory), platformSpec, build);
      } else {
        build();
      }
    }
  } catch (error) {
    if (targetDirectory) removeDirectory(targetDirectory);
    throw error;
  }
  try {
    if (platformSpec.platform === 'win32' || platformSpec.platform === 'linux') {
      const unpackedDirectory = path.join(target, platformSpec.unpackedDirectory);
      try {
        if (platformSpec.platform === 'win32') {
          stageWindowsUpdaterConfig({ appDirectory: unpackedDirectory, targetDirectory, version: readVersion() });
          await assertWindowsUpdaterConfig(unpackedDirectory);
        } else {
          await stageLinuxUpdaterConfig({ appDirectory: unpackedDirectory, targetDirectory, version: readVersion(), manifest: electronManifest });
        }
      } finally {
        removeDirectory(targetDirectory);
      }
    }
    assertPrepackagedApp(path.join(target, platformSpec.unpackedDirectory), platformSpec);
    await assertBuildSourceUnchanged(buildProvenance);
  } catch (error) {
    removeDirectory(target);
    throw error;
  }
} else {
  await packageRelease(electronBuilderCli, options.builderArgs, platformSpec);
}

console.log(`Electron ${platform} ${mode} package completed without launching or installing the generated application.`);

async function packageRelease(electronBuilder, builderArgs, spec) {
  if (spec.platform === 'win32') {
    await packageWindowsRelease(electronBuilder, builderArgs, spec);
    return;
  }
  if (spec.platform === 'darwin') {
    await packageMacRelease(electronBuilder, builderArgs, spec);
    return;
  }
  await packageLinuxRelease(electronBuilder, builderArgs, spec);
}

function assertUpdaterVersionOwner(directory, spec, expected) {
  const asar = path.join(directory, spec.resourcesDirectory, 'app.asar');
  const artifact = verifyPackagedWindowsUpdaterVersion(asar, root);
  if (artifact.sha256 !== expected.sha256 || artifact.size !== expected.size) {
    throw new Error('Packaged ASAR updater owner differs from the exact Rust build.');
  }
}

function stageUpdaterVersionOwner(directory, spec, build) {
  let receipt;
  withStagedWindowsUpdaterVersion(root, expected => {
    build();
    assertUpdaterVersionOwner(directory, spec, expected);
    receipt = expected;
  });
  return receipt;
}

function stageWindowsApplication(mode, stage, targetDirectory, electronBuilder, builderArgs, env) {
  // Build first and launch the owner directly. Keeping Cargo out of the
  // process chain preserves the Node parent-loss job and leaves the target
  // unlocked for the existing afterPack provenance command.
  runExecutable('Rust Windows packaging owner', 'cargo', [
    '+1.95.0', 'build', '--release', '--locked', '--offline',
    '--manifest-path', path.join(root, 'crates', 'relai-appimage-feed', 'Cargo.toml'),
    '--target-dir', targetDirectory
  ]);
  const archiveOwner = path.join(targetDirectory, 'release', 'relai-appimage-feed.exe');
  const archiveBytes = mode === '--windows-release-stage' ? fs.readFileSync(archiveOwner) : null;
  const output = mode === '--windows-release-stage' ? stage : target;
  withWindowsClipboardPin(electronRoot, mode === '--windows-release-stage' ? desktopBackend : null, () =>
    stageUpdaterVersionOwner(path.join(output, platformSpec.unpackedDirectory), platformSpec,
      () => runExecutable('Rust Windows unpacked staging', archiveOwner, [
        mode, stage, process.execPath, electronBuilder, ...builderArgs
      ], { cwd: electronRoot, env: { ...env, REL_AI_WINDOWS_BUILD_TARGET: targetDirectory } })));
  return { archiveOwner, archiveBytes };
}

async function packageWindowsRelease(electronBuilder, builderArgs, spec) {
  const releaseStartedAt = Date.now();
  const stagingRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'rel-ai-mcp-windows-release-'));
  const prepackaged = path.join(stagingRoot, spec.unpackedDirectory);
  const targetRoot = path.join(stagingRoot, '.artifact-targets');
  const portablePrepackaged = path.join(targetRoot, 'portable-win-unpacked');
  let completed = false;
  try {
    const stagingStartedAt = Date.now();
    const { archiveOwner, archiveBytes } = stageWindowsApplication('--windows-release-stage', stagingRoot,
      path.join(targetRoot, 'feed-target'), electronBuilder, builderArgs, { ...process.env, REL_AI_TARGET_PLATFORM: spec.platform });
    assertPrepackagedApp(prepackaged, spec);
    console.log(`[electron-package] Shared Windows unpacked application prepared in ${formatDuration(Date.now() - stagingStartedAt)}.`);

    const cloneStartedAt = Date.now();
    fs.mkdirSync(targetRoot, { recursive: true });
    runExecutable('Rust Windows portable input', 'cargo', [
      '+1.95.0', 'run', '--release', '--locked', '--offline',
      '--manifest-path', path.join(root, 'crates', 'relai-appimage-feed', 'Cargo.toml'),
      '--target-dir', path.join(targetRoot, 'feed-target'),
      '--', '--windows-portable-input', fs.realpathSync(stagingRoot)
    ]);
    assertPrepackagedApp(portablePrepackaged, spec);
    if (fs.existsSync(path.join(portablePrepackaged, 'resources', 'app-update.yml'))) {
      throw new Error('The Windows portable application must not contain updater configuration.');
    }
    stageWindowsUpdaterConfig({ appDirectory: prepackaged, targetDirectory: path.join(targetRoot, 'feed-target'), version: readVersion() });
    await assertWindowsUpdaterConfig(prepackaged);
    console.log(`[electron-package] Isolated portable working copy prepared in ${formatDuration(Date.now() - cloneStartedAt)}.`);

    const artifactStartedAt = Date.now();
    const artifactEnvironment = {
      ...process.env,
      REL_AI_TARGET_PLATFORM: spec.platform,
      // The ordinary NSIS and its guarded verification build use the same
      // stable launcher. This controls only the existing NSIS close guard.
      REL_AI_WINDOWS_INSTALLED_BOOTSTRAP: '1',
      ELECTRON_BUILDER_COMPRESSION_LEVEL: RELEASE_ARCHIVE_COMPRESSION_LEVEL
    };
    // The pinned owner drains both builders, checks the final setup/map,
    // creates the feed and collects the four private outputs before returning.
    const version = readVersion();
    const bootstrapTarget = path.join(targetRoot, 'bootstrap-target');
    // The completed --dir pass has applied fuses, PE edits, and any signing.
    // Each wrapper starts its own measured launcher in its independent input.
    const peLibrary = await loadWindowsPeLibrary(electronRoot, electronLockfile);
    let launcherEnv;
    const launcherArgs = [
      '--locked', '--offline', '--features', 'clipboard-launcher-turn',
      '--manifest-path', path.join(root, 'crates', 'relai-windows-launcher', 'Cargo.toml'),
      '--target', 'x86_64-pc-windows-msvc', '--target-dir', bootstrapTarget
    ];
    const bootstrap = stageWindowsBootstrap({
      directory: prepackaged, version, measuredBackend: desktopBackend, peLibrary,
      build(pins) {
        launcherEnv = { ...artifactEnvironment, ...pins };
        runExecutable('Rust Windows installed bootstrap', 'cargo', [
          '+1.95.0', 'build', '--release', ...launcherArgs
        ], { env: launcherEnv });
        return path.join(bootstrapTarget, 'x86_64-pc-windows-msvc', 'release', 'relai-windows-launcher.exe');
      }
    });
    // The stock Portable wrapper still ExecWaits the canonical inner EXE.
    // Use a separate feature and output directory, never the NSIS role or
    // a registry exception. The wrapper, its arguments and feed stay stock.
    const portableTarget = path.join(targetRoot, 'portable-bootstrap-target');
    const portableArgs = [
      '--locked', '--offline', '--features', 'portable-clipboard-turn',
      '--manifest-path', path.join(root, 'crates', 'relai-windows-launcher', 'Cargo.toml'),
      '--target', 'x86_64-pc-windows-msvc', '--target-dir', portableTarget
    ];
    let portableEnv;
    const portableBootstrap = stageWindowsPortableBootstrap({
      directory: portablePrepackaged, version, measuredBackend: desktopBackend, peLibrary,
      expectedAsarSha256: bootstrap.asarSha256,
      build(pins) {
        portableEnv = { ...process.env, ...pins };
        runExecutable('Rust Windows Portable bootstrap', 'cargo', [
          '+1.95.0', 'build', '--release', ...portableArgs
        ], { env: portableEnv });
        return path.join(portableTarget, 'x86_64-pc-windows-msvc', 'release', 'relai-windows-launcher.exe');
      }
    });
    if (portableBootstrap.launcherSha256 === bootstrap.launcherSha256) {
      throw new Error('The Windows Portable bootstrap must not reuse the NSIS launcher.');
    }
    runExecutable('Rust Windows archive builds', archiveOwner, [
      '--windows-archives', version, stagingRoot, process.execPath, electronBuilder, ...builderArgs
    ], { cwd: electronRoot, env: artifactEnvironment });
    console.log(`[electron-package] NSIS and portable artifacts completed in parallel in ${formatDuration(Date.now() - artifactStartedAt)}.`);

    if (readVersion() !== version) throw new Error('Release version changed during Windows archive assembly.');
    const canonical = releaseArtifactNames(version);
    const requiredArtifacts = [canonical.installer, canonical.portable, canonical.blockmap, canonical.metadata];
    {
      if (!path.isAbsolute(process.env.ProgramFiles || '')) throw new Error('Windows ProgramFiles is unavailable.');
      if (!launcherEnv || !portableEnv) throw new Error('Windows bootstraps did not compile the measured pins.');
      const zip = path.join(process.env.ProgramFiles, '7-Zip', '7z.exe');
      const verifiedPayload = verifyWindowsBootstrapArchive({
        zip,
        installer: path.join(stagingRoot, canonical.installer),
        directory: targetRoot,
        bootstrap
      });
      const verifiedPortable = verifyWindowsPortableBootstrapArchive({
        zip, wrapper: path.join(stagingRoot, canonical.portable), directory: targetRoot, bootstrap: portableBootstrap
      });
      const runProof = (name, args = launcherArgs, env = launcherEnv, input = verifiedPayload) => spawnSync('cargo', [
        '+1.95.0', 'test', '--release', ...args,
        '--', '--ignored', '--color', 'never', '--exact', name
      ], {
        cwd: root, env: { ...env, RELAI_WINDOWS_BOOTSTRAP_TEST_ROOT: input },
        stdio: ['ignore', 'pipe', 'inherit'], windowsHide: true,
        encoding: 'utf8', maxBuffer: 64 * 1024
      });
      const proof = runProof('windows::process::tests::pins_measured_inert_backend_through_process_and_pipe_drain');
      const output = proof.stdout || '';
      const failurePrefix = 'RELAI_WINDOWS_INERT_BACKEND_FAILURE=';
      if (proof.error || proof.signal || proof.status !== 0
          || output.includes(failurePrefix)
          || !/^test result: ok\. 1 passed; 0 failed; 0 ignored;/m.test(output)) {
        // Cargo/libtest stdout can contain private context. Only report one
        // complete, allowlisted failure line from a test process that exited.
        const failure = /(?:^|\n)RELAI_WINDOWS_INERT_BACKEND_FAILURE=([a-z-]{1,32})\r?\n/.exec(output);
        const stages = [
          'fixture-root', 'compiled-pin', 'archive-directory', 'wrong-pin-accepted', 'image-pin',
          'suspended-launch', 'image-not-pending', 'image-named-identity', 'image-kernel-query',
          'image-native-encoding', 'image-native-name', 'image-opened-spelling', 'other-image', 'short-archive-image',
          'write-pin', 'delete-pin', 'resume',
          'exit-wait', 'exit-query', 'exit-status', 'pipe-peek', 'pipe-still-open', 'pipe-limit',
          'pipe-read', 'help-output', 'final-image'
        ];
        let stage = 'native-failure';
        if (proof.error) stage = 'runner-error';
        else if (proof.signal) stage = 'runner-signal';
        else if (proof.status === 0) stage = 'missing-success';
        else if (Number.isInteger(proof.status) && failure && stages.includes(failure[1])
            && output.indexOf(failurePrefix) === output.lastIndexOf(failurePrefix)) stage = failure[1];
        throw new Error(`The measured inert Windows backend process proof was not confirmed (stage=${stage}).`);
      }
      console.log('RELAI_WINDOWS_INERT_BACKEND_PIN=archive-image-matched-exit-and-pipe-drained');
      const jobTest = 'windows::process::clipboard::tests::inert_archived_image_is_created_inside_exact_worker_job';
      const job = runProof(jobTest);
      if (job.error || job.signal || job.status !== 0
          || !/^test result: ok\. 1 passed; 0 failed; 0 ignored;/m.test(job.stdout || '')) {
        throw new Error('The measured Windows worker was not confirmed inside its creation Job.');
      }
      const portableJob = runProof(jobTest, portableArgs, portableEnv, verifiedPortable);
      if (portableJob.error || portableJob.signal || portableJob.status !== 0
          || !/^test result: ok\. 1 passed; 0 failed; 0 ignored;/m.test(portableJob.stdout || '')) {
        throw new Error('The measured Portable worker was not confirmed inside its creation Job.');
      }
      const drain = runProof('windows::extraction::drain::tests::retire_after_main',
        portableArgs, portableEnv, verifiedPortable);
      if (drain.error || drain.signal || drain.status !== 0
          || !/^test result: ok\. 1 passed; 0 failed; 0 ignored;/m.test(drain.stdout || '')) {
        throw new Error('The Portable launcher did not prove same-image child retirement after Main exit.');
      }
      console.log('RELAI_WINDOWS_PORTABLE_BOOTSTRAP=rust exact archive inventory inert worker Job');
      // Installed and standalone-unpacked roles have intentionally different
      // entry points. The existing direct unpacked checks must test Electron.
      bootstrap.restoreUnpacked();
      console.log('RELAI_WINDOWS_INSTALLED_BOOTSTRAP=rust exact archive inventory');
    }
    // Verify the exact collected bytes, before cleanup or any dist promotion.
    await verifyWindowsFeedConsumer({
      directory: stagingRoot, resources: path.join(prepackaged, 'resources'), version, manifest: electronManifest
    });
    if (options.verifyWindowsArchives) {
      if (!archiveBytes.equals(fs.readFileSync(archiveOwner))) throw new Error('Private Windows archive binary changed.');
      runNode('Windows archive owner verification', path.join(root, 'test', 'electron-platform-unit.mjs'),
        ['--verify-windows-archive-owner', archiveOwner]);
    }
    // Retain the same executable, not a second build. A same-volume rename
    // lets the existing target cleanup gate run before any local dist changes.
    const ownerDirectory = fs.mkdtempSync(path.join(stagingRoot, '.dist-owner-'));
    try {
      const executable = path.join(ownerDirectory, path.basename(archiveOwner));
      const identity = fs.lstatSync(archiveOwner, { bigint: true });
      if (!identity.isFile()) throw new Error('Expected an ordinary Windows packaging owner.');
      fs.renameSync(archiveOwner, executable);
      removeDirectory(targetRoot);
      const promoted = await promoteReleaseOutput({
        stagingRoot,
        destinationRoot: path.join(root, 'dist'),
        spec,
        requiredArtifacts,
        windowsOwner: { executable, identity, archiveBytes }
      });
      console.log(`Current Windows unpacked application: ${path.relative(root, promoted.unpackedPath)}`);
    } finally {
      removeDirectory(ownerDirectory);
    }
    console.log(`[electron-package] Windows release packaging completed in ${formatDuration(Date.now() - releaseStartedAt)}.`);
    completed = true;
  } finally {
    finishStaging(stagingRoot, completed);
  }
}

async function packageLinuxRelease(electronBuilder, builderArgs, spec) {
  const releaseStartedAt = Date.now();
  const stagingRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'rel-ai-mcp-linux-release-'));
  const stagingOutputArg = `--config.directories.output=${stagingRoot}`;
  const prepackaged = path.join(stagingRoot, spec.unpackedDirectory);
  const artifactOutput = path.join(stagingRoot, '.artifact-targets', 'linux-output');
  const targetDirectory = path.join(stagingRoot, '.artifact-targets', 'feed-target');
  const environment = {
    ...process.env,
    REL_AI_TARGET_PLATFORM: spec.platform,
    REL_AI_LINUX_BUILD_TARGET: targetDirectory,
    ELECTRON_BUILDER_COMPRESSION_LEVEL: RELEASE_ARCHIVE_COMPRESSION_LEVEL
  };
  let completed = false;
  try {
    // Linux release alone gets the fixed-argv helper; never write a native probe to the checkout's bin/.
    const probeRoot = path.join(stagingRoot, '.system-git-probe');
    fs.mkdirSync(probeRoot);
    const systemGitProbe = buildSystemGitProbe({ rootDir: root, outputRoot: probeRoot });
    const stagingStartedAt = Date.now();
    const updaterOwner = stageUpdaterVersionOwner(prepackaged, spec,
      () => runNode('Electron Linux release staging', electronBuilder, [
        spec.builderFlag,
        ...architectureArgs(spec),
        '--dir',
        stagingOutputArg,
        '--publish', 'never',
        ...builderArgs
      ], { cwd: electronRoot, env: environment }));
    assertPrepackagedApp(prepackaged, spec);
    const resources = path.join(prepackaged, spec.resourcesDirectory);
    const provenanceBytes = fs.readFileSync(path.join(resources, 'build-provenance.json'));
    runExecutable('Rust Linux system Git probe staging', 'cargo', [
      '+1.95.0', 'run', '--release', '--locked', '--offline',
      '--manifest-path', path.join(root, 'crates', 'relai-appimage-feed', 'Cargo.toml'),
      '--target-dir', targetDirectory,
      '--', '--linux-system-git-probe', path.resolve(stagingRoot), systemGitProbe.sha256
    ]);
    assertPrepackagedApp(prepackaged, spec, systemGitProbe);
    console.log(`[electron-package] Shared Linux unpacked application prepared in ${formatDuration(Date.now() - stagingStartedAt)}.`);

    const artifactStartedAt = Date.now();
    const version = readVersion();
    const canonical = releaseArtifactNames(version);
    // Seal the AppImage before adding the DEB-only package-type marker to
    // the shared prepackaged tree. Never build these two targets concurrently.
    const archiveTargets = options.appImageOnly ? ['AppImage'] : ['AppImage', 'deb'];
    for (const archiveTarget of archiveTargets) {
      const verifyConfig = await stageLinuxUpdaterConfig({
        appDirectory: prepackaged, targetDirectory, version, manifest: electronManifest, deb: archiveTarget === 'deb'
      });
      runNode('Linux artifact packaging', electronBuilder, [
        spec.builderFlag, archiveTarget, ...architectureArgs(spec),
        '--prepackaged', prepackaged,
        `--config.directories.output=${artifactOutput}`,
        '--publish', 'never',
        ...builderArgs
      ], { cwd: electronRoot, env: environment });
      verifyConfig();
      // AppImage and the optional stock Electron DEB use this same prepackaged ASAR.
      assertUpdaterVersionOwner(prepackaged, spec, updaterOwner);
      if (!provenanceBytes.equals(fs.readFileSync(path.join(resources, 'build-provenance.json')))) {
        throw new Error('The Linux archive builder changed the staged build provenance.');
      }
      if (!fs.lstatSync(path.join(artifactOutput, canonical.linuxAppImage)).isFile()) throw new Error('Missing sealed AppImage.');
    }
    console.log(`[electron-package] ${archiveTargets.join(' and ')} completed in ${formatDuration(Date.now() - artifactStartedAt)}.`);

    const requiredArtifacts = linuxArtifactNames(canonical);
    if (options.appImageOnly && fs.readdirSync(artifactOutput).some(isDebArtifact)) {
      throw new Error('The AppImage-only release unexpectedly built a DEB.');
    }
    // Rust owns both updater configuration and feeds. The archive builder
    // still embeds the AppImage differential map.
    runExecutable('Rust Linux updater feed', 'cargo', [
      '+1.95.0', 'run', '--release', '--locked', '--offline',
      '--manifest-path', path.join(root, 'crates', 'relai-appimage-feed', 'Cargo.toml'),
      '--target-dir', targetDirectory,
      '--', artifactOutput, version, ...(options.appImageOnly ? [] : ['--include-deb'])
    ]);
    runExecutable('Rust Linux private artifact collection', 'cargo', [
      '+1.95.0', 'run', '--release', '--locked', '--offline',
      '--manifest-path', path.join(root, 'crates', 'relai-appimage-feed', 'Cargo.toml'),
      '--target-dir', targetDirectory,
      '--', '--linux-collect', path.resolve(stagingRoot), version, ...(options.appImageOnly ? [] : ['--include-deb'])
    ]);
    // Resolve and verify the exact collected bytes before cleanup or promotion.
    await verifyLinuxFeedConsumer({
      directory: stagingRoot, resources, version, includeDeb: !options.appImageOnly,
      publish: electronManifest.build.publish[0]
    });
    removeDirectory(path.join(stagingRoot, '.artifact-targets'));

    const promoted = await promoteReleaseOutput({
      stagingRoot,
      destinationRoot: path.join(root, 'dist'),
      spec,
      requiredArtifacts,
      systemGitProbe
    });
    console.log(`Current Linux unpacked application: ${path.relative(root, promoted.unpackedPath)}`);
    console.log(`[electron-package] Linux release packaging completed in ${formatDuration(Date.now() - releaseStartedAt)}.`);
    completed = true;
  } finally {
    finishStaging(stagingRoot, completed);
  }
}

async function packageMacRelease(electronBuilder, builderArgs, spec) {
  const releaseStartedAt = Date.now();
  const stagingRoot = fs.mkdtempSync(path.join(os.tmpdir(), `rel-ai-mcp-macos-${targetArch}-release-`));
  const stagingOutputArg = `--config.directories.output=${stagingRoot}`;
  const prepackaged = path.join(stagingRoot, spec.unpackedDirectory);
  const artifactOutput = path.join(stagingRoot, '.artifact-targets', 'mac-output');
  // macOS releases intentionally avoid Developer ID discovery and notarization credentials.
  // electron/package.json keeps mac.identity=null; this wrapper applies a deterministic ad-hoc
  // signature to the completed .app before DMG creation so bundle integrity can be verified.
  const environment = {
    ...process.env,
    REL_AI_TARGET_PLATFORM: spec.platform,
    REL_AI_TARGET_ARCH: targetArch,
    CSC_IDENTITY_AUTO_DISCOVERY: 'false',
    ELECTRON_BUILDER_COMPRESSION_LEVEL: RELEASE_ARCHIVE_COMPRESSION_LEVEL
  };
  let completed = false;
  try {
    const stagingStartedAt = Date.now();
    runNode('Electron macOS release staging', electronBuilder, [
      spec.builderFlag,
      ...architectureArgs(spec),
      '--dir',
      stagingOutputArg,
      '--publish', 'never',
      ...builderArgs
    ], { cwd: electronRoot, env: environment });
    assertPrepackagedApp(prepackaged, spec);
    const appBundle = path.join(prepackaged, spec.executableName.split('/Contents/MacOS/')[0]);
    runExecutable('macOS ad-hoc application signing', '/usr/bin/codesign', ['--force', '--deep', '--sign', '-', appBundle]);
    runExecutable('macOS ad-hoc application verification', '/usr/bin/codesign', ['--verify', '--deep', '--strict', '--verbose=2', appBundle]);
    console.log(`[electron-package] Shared macOS ${targetArch} unpacked application prepared and ad-hoc signed in ${formatDuration(Date.now() - stagingStartedAt)}.`);

    const artifactStartedAt = Date.now();
    runNode('DMG artifact packaging', electronBuilder, [
      spec.builderFlag, 'dmg',
      ...architectureArgs(spec),
      '--prepackaged', appBundle,
      `--config.directories.output=${artifactOutput}`,
      '--publish', 'never',
      ...builderArgs
    ], { cwd: electronRoot, env: environment });
    console.log(`[electron-package] macOS ${targetArch} DMG completed in ${formatDuration(Date.now() - artifactStartedAt)}.`);

    const version = readVersion();
    const canonical = releaseArtifactNames(version);
    const dmg = targetArch === 'arm64' ? canonical.macDmgArm64 : canonical.macDmgX64;
    const requiredArtifacts = [dmg];
    collectArtifactFiles(artifactOutput, stagingRoot, requiredArtifacts);
    removeDirectory(path.join(stagingRoot, '.artifact-targets'));

    const promoted = await promoteReleaseOutput({
      stagingRoot,
      destinationRoot: path.join(root, 'dist'),
      spec,
      requiredArtifacts
    });
    console.log(`Current macOS ${targetArch} unpacked application: ${path.relative(root, promoted.unpackedPath)}`);
    console.log(`[electron-package] macOS ${targetArch} release packaging completed in ${formatDuration(Date.now() - releaseStartedAt)}.`);
    completed = true;
  } finally {
    finishStaging(stagingRoot, completed);
  }
}

function collectArtifactFiles(sourceDirectory, destinationDirectory, names) {
  for (const name of names) {
    const source = path.join(sourceDirectory, name);
    if (!fs.existsSync(source) || !fs.statSync(source).isFile()) {
      throw new Error(`Artifact build did not produce ${name} in ${sourceDirectory}.`);
    }
    promoteFile(source, path.join(destinationDirectory, name));
  }
}

function releaseOutputSafetyTargets(destinationRoot, spec) {
  const canonical = releaseArtifactNames(readVersion());
  const canonicalNames = spec.platform === 'win32'
    ? [canonical.installer, canonical.portable, canonical.blockmap, canonical.metadata]
    : spec.platform === 'linux'
      ? linuxArtifactNames(canonical)
      : [targetArch === 'arm64' ? canonical.macDmgArm64 : canonical.macDmgX64];
  const targets = new Set([
    ...canonicalNames,
    canonical.checksums,
    canonical.sbom,
    'release-assets.txt',
    spec.markerName
  ].map(name => path.join(destinationRoot, name)));
  if (fs.existsSync(destinationRoot)) {
    for (const entry of fs.readdirSync(destinationRoot, { withFileTypes: true })) {
      if (entry.isFile() && isManagedReleaseArtifact(entry.name, spec.platform)) {
        targets.add(path.join(destinationRoot, entry.name));
      }
    }
  }
  return [...targets];
}

async function promoteReleaseOutput({ stagingRoot, destinationRoot, spec, requiredArtifacts, systemGitProbe, windowsOwner }) {
  await assertBuildSourceUnchanged(buildProvenance);
  const prepackaged = path.join(stagingRoot, spec.unpackedDirectory);
  assertPrepackagedApp(prepackaged, spec, systemGitProbe);
  const stagingFileEntries = fs.readdirSync(stagingRoot, { withFileTypes: true })
    .filter(entry => entry.isFile());
  const ignoredDiagnostics = stagingFileEntries
    .map(entry => entry.name)
    .filter(isBuilderDiagnosticArtifact);
  if (ignoredDiagnostics.length > 0) {
    console.log(`[electron-package] Ignored electron-builder diagnostics: ${ignoredDiagnostics.join(', ')}.`);
  }
  const artifactEntries = stagingFileEntries
    .filter(entry => requiredArtifacts.includes(entry.name));
  const artifactNames = new Set(artifactEntries.map(entry => entry.name));
  for (const required of requiredArtifacts) {
    if (!artifactNames.has(required)) {
      throw new Error(`Release staging is missing the canonical ${spec.platform} artifact ${required}.`);
    }
  }
  const unexpected = stagingFileEntries
    .map(entry => entry.name)
    .filter(name => isPlatformReleaseArtifact(name, spec.platform)
      && !isBuilderDiagnosticArtifact(name)
      && !requiredArtifacts.includes(name));
  if (unexpected.length > 0) {
    throw new Error(`Release staging contains unexpected ${spec.platform} artifacts: ${unexpected.join(', ')}.`);
  }

  const version = readVersion();
  const checkWindowsOwner = () => {
    if (!windowsOwner || destinationRoot !== path.join(root, 'dist')) {
      throw new Error('Expected the Windows packaging owner and project dist directory.');
    }
    const { executable, identity, archiveBytes } = windowsOwner;
    const current = fs.lstatSync(executable, { bigint: true });
    if (!current.isFile() || current.dev !== identity.dev || current.ino !== identity.ino
      || !archiveBytes.equals(fs.readFileSync(executable))) {
      throw new Error('Windows packaging owner changed before local artifact transfer.');
    }
  };
  if (spec.platform === 'win32') checkWindowsOwner();
  const invalidatedEvidence = invalidateDerivedReleaseEvidence(destinationRoot, version);
  if (invalidatedEvidence.length > 0) {
    console.log(`Invalidated stale release evidence: ${invalidatedEvidence.join(', ')}`);
  }
  fs.mkdirSync(destinationRoot, { recursive: true });
  const incomingNames = new Set(artifactEntries.map(entry => entry.name));
  removeObsoleteReleaseArtifacts(destinationRoot, incomingNames, spec.platform);
  if (spec.platform === 'win32') {
    runExecutable('Rust Windows local dist artifacts', windowsOwner.executable, [
      fs.realpathSync(stagingRoot), version, '--windows-dist'
    ]);
  } else {
    for (const entry of artifactEntries) {
      promoteFile(path.join(stagingRoot, entry.name), path.join(destinationRoot, entry.name));
    }
  }

  // Do not clear an earlier application if its copy owner was lost while
  // transferring the installer. Check once more after any controller wait.
  if (spec.platform === 'win32') checkWindowsOwner();
  const preferredUnpacked = path.join(destinationRoot, spec.unpackedDirectory);
  let unpackedPath = preferredUnpacked;
  try {
    assertSafeControllerOperation({ operation: 'package', targetPaths: [preferredUnpacked] });
    removeDirectory(preferredUnpacked);
  } catch (error) {
    const buildId = `${spec.platform}-${new Date().toISOString().replace(/[:.]/g, '-')}-${process.pid}`;
    unpackedPath = path.join(destinationRoot, 'unpacked-builds', buildId);
    console.warn(`[electron-package] Existing dist/${spec.unpackedDirectory} is locked and was preserved. Current unpacked output will be written to ${path.relative(root, unpackedPath)}. ${messageOf(error)}`);
  }
  if (spec.platform === 'win32') {
    checkWindowsOwner();
    runExecutable('Rust Windows current unpacked application', windowsOwner.executable, [
      '--windows-current-unpacked', fs.realpathSync(stagingRoot), path.basename(unpackedPath)
    ]);
  } else {
    fs.mkdirSync(path.dirname(unpackedPath), { recursive: true });
    fs.cpSync(prepackaged, unpackedPath, {
      recursive: true,
      force: true,
      verbatimSymlinks: spec.platform === 'darwin'
    });

    if (systemGitProbe) assertPrepackagedApp(unpackedPath, spec, systemGitProbe);

    const marker = {
      schemaVersion: 2,
      generatedAt: new Date().toISOString(),
      platform: spec.platform,
      relativePath: path.relative(destinationRoot, unpackedPath).replaceAll('\\', '/'),
      preferredPathAvailable: unpackedPath === preferredUnpacked
    };
    writeJsonAtomic(path.join(destinationRoot, spec.markerName), marker);
  }
  removeObsoleteUnpackedBuilds(path.join(destinationRoot, 'unpacked-builds'), unpackedPath, spec.platform);
  return { unpackedPath, artifactNames: [...incomingNames].sort() };
}

function removeObsoleteUnpackedBuilds(directory, currentPath, platform) {
  if (!fs.existsSync(directory)) return;
  const current = path.resolve(currentPath);
  const prefix = `${platform}-`;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    if (!entry.isDirectory() || !entry.name.startsWith(prefix)) continue;
    const candidate = path.join(directory, entry.name);
    if (path.resolve(candidate) === current) continue;
    try {
      assertSafeControllerOperation({ operation: 'package', targetPaths: [candidate] });
      removeDirectory(candidate);
    } catch (error) {
      console.warn(`[electron-package] Obsolete unpacked output is still locked and was preserved: ${path.relative(root, candidate)}. ${messageOf(error)}`);
    }
  }
  try {
    if (fs.readdirSync(directory).length === 0) fs.rmdirSync(directory);
  } catch {}
}

function removeObsoleteReleaseArtifacts(directory, incomingNames, platform) {
  if (!fs.existsSync(directory)) return;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    if (!entry.isFile() || incomingNames.has(entry.name)) continue;
    if (!isManagedReleaseArtifact(entry.name, platform)) continue;
    fs.rmSync(path.join(directory, entry.name), { force: true, maxRetries: 5, retryDelay: 200 });
  }
}

function isBuilderDiagnosticArtifact(name) {
  return /^builder-(?:debug|effective-config)\.ya?ml$/i.test(name);
}

function linuxArtifactNames(canonical) {
  return [canonical.linuxAppImage, ...(!options.appImageOnly ? [canonical.linuxDeb] : []), canonical.linuxMetadata];
}

function isDebArtifact(name) {
  return /\.deb$/i.test(name);
}

function isManagedReleaseArtifact(name, platform) {
  // AppImage-only builds must not clean up the independent native DEB.
  return !(platform === 'linux' && options.appImageOnly && isDebArtifact(name))
    && isPlatformReleaseArtifact(name, platform);
}

function isPlatformReleaseArtifact(name, platform) {
  if (platform === 'win32') {
    return /(?:\.exe|\.exe\.blockmap|^latest\.ya?ml$)/i.test(name) || isBuilderDiagnosticArtifact(name);
  }
  if (platform === 'darwin') {
    return new RegExp(`-mac-${targetArch}\\.dmg$`, 'i').test(name) || isBuilderDiagnosticArtifact(name);
  }
  return /(?:\.AppImage|\.deb|^latest-linux\.ya?ml$)/i.test(name) || isBuilderDiagnosticArtifact(name);
}

function promoteFile(source, destination) {
  const temporary = `${destination}.${process.pid}.${Date.now()}.tmp`;
  fs.copyFileSync(source, temporary);
  try {
    fs.rmSync(destination, { force: true, maxRetries: 5, retryDelay: 200 });
    fs.renameSync(temporary, destination);
  } catch (error) {
    fs.rmSync(temporary, { force: true });
    throw new Error(`Could not promote release artifact ${path.basename(destination)}.`, { cause: error });
  }
}

function writeJsonAtomic(destination, value) {
  const temporary = `${destination}.${process.pid}.tmp`;
  fs.writeFileSync(temporary, `${JSON.stringify(value, null, 2)}\n`, 'utf8');
  fs.rmSync(destination, { force: true, maxRetries: 5, retryDelay: 200 });
  fs.renameSync(temporary, destination);
}

function parseArgs(argv) {
  let mode = '';
  let platform = '';
  let appImageOnly = false;
  let verifyWindowsArchives = false;
  let windowsInstalledBootstrap = false;
  const builderArgs = [];
  for (let index = 0; index < argv.length; index += 1) {
    const value = argv[index];
    if (value === '--mode') mode = String(argv[++index] || '');
    else if (value === '--platform') platform = String(argv[++index] || '');
    else if (value === '--appimage-only') appImageOnly = true;
    else if (value === '--verify-windows-archive-owner') verifyWindowsArchives = true;
    else if (value === '--windows-installed-bootstrap') windowsInstalledBootstrap = true;
    else if (value === '--') builderArgs.push(...argv.slice(index + 1));
    else builderArgs.push(value);
  }
  return { mode, platform, appImageOnly, verifyWindowsArchives, windowsInstalledBootstrap, builderArgs };
}

function assertSafeBuilderArgs(args) {
  const reserved = new Set([
    '--dir', '--prepackaged', '--pd', '--win', '--windows', '-w', '--mac', '--linux',
    '--x64', '--arm64', '--ia32', '--config.directories.output'
  ]);
  const conflict = args.find(value => reserved.has(String(value).split('=')[0]));
  if (conflict) throw new Error(`Builder argument ${conflict} is controlled by the guarded packaging workflow.`);
}

function assertSupportedBuildHost(spec, architecture) {
  if (process.platform !== spec.platform) {
    throw new Error(`${spec.platform} Electron packaging must run on a ${spec.platform} build host. Current host: ${process.platform}.`);
  }
  if (spec.platform === 'darwin' && process.arch !== architecture) {
    throw new Error('The packaged desktop backend requires a native macOS build for the selected architecture.');
  }
  if (spec.platform !== 'darwin' && (process.arch !== 'x64' || architecture !== 'x64')) {
    throw new Error(`Rel.AI ${spec.platform} packaging currently supports x64 only. Host architecture: ${process.arch}; target: ${architecture}.`);
  }
}

function assertSystemGitProbeAbsent(directory) {
  const native = path.join(directory, path.posix.dirname(SYSTEM_GIT_PROBE_BINARY_PATH));
  if (fs.lstatSync(native, { throwIfNoEntry: false })) {
    throw new Error('Unreviewed Linux native resources found outside the private release staging directory.');
  }
}

function assertPrepackagedApp(directory, spec, systemGitProbe) {
  const executable = path.join(directory, spec.executableName);
  const resources = path.join(directory, spec.resourcesDirectory || 'resources');
  if (!fs.existsSync(executable) || !fs.statSync(executable).isFile()) {
    throw new Error(`Release staging did not produce ${executable}.`);
  }
  if (spec.platform !== 'win32' && (fs.statSync(executable).mode & 0o111) === 0) {
    throw new Error(`Release staging produced a non-executable ${spec.platform} binary: ${executable}.`);
  }
  if (!fs.existsSync(resources) || !fs.statSync(resources).isDirectory()) {
    throw new Error(`Release staging did not produce ${resources}.`);
  }
  if (systemGitProbe) {
    if (spec.platform !== 'linux' || targetArch !== 'x64') throw new Error('Linux system Git resources require Linux x64 release packaging.');
    verifySystemGitProbe(resources, systemGitProbe);
    const directory = path.join(resources, path.posix.dirname(SYSTEM_GIT_PROBE_BINARY_PATH));
    if (fs.readdirSync(directory).sort().join('\n') !== systemGitProbeAssets.map(asset => path.posix.basename(asset)).sort().join('\n')) {
      throw new Error('Unexpected file in packaged Linux system Git resources.');
    }
  } else {
    assertSystemGitProbeAbsent(resources);
  }
  verifyDesktopBackend(resources, desktopBackend);
  if (spec.platform === 'win32') {
    verifyWindowsClipboardPin(path.join(resources, 'app.asar'), mode === 'release' ? desktopBackend : null, electronRoot);
  }
  if (spec.platform === 'win32' || spec.platform === 'linux') {
    const record = normalizeBuildProvenance(JSON.parse(fs.readFileSync(path.join(resources, 'build-provenance.json'), 'utf8')));
    if (!record || ['version', 'sourceRevision', 'sourceFingerprint', 'dirty'].some(key => record[key] !== buildProvenance[key])) {
      throw new Error(`${spec.platform === 'win32' ? 'Windows' : 'Linux'} package provenance does not match the measured source snapshot.`);
    }
  }
  for (const { assetPath, size, sha256 } of builtWasmAssets) {
    const wasm = path.join(resources, assetPath);
    const stat = fs.lstatSync(wasm, { throwIfNoEntry: false });
    if (!stat?.isFile() || stat.size !== size
      || crypto.createHash('sha256').update(fs.readFileSync(wasm)).digest('hex') !== sha256) {
      throw new Error(`Packaged WASM module differs from the canonical Rust build: ${assetPath}`);
    }
  }
}

async function assertWindowsUpdaterConfig(directory) {
  const { verifyWindowsUpdaterConfig } = await import('../electron/scripts/resolve-updater-feed.js');
  verifyWindowsUpdaterConfig({ resources: path.join(directory, 'resources'), manifest: electronManifest });
}

function architectureArgs(spec) {
  if (spec.platform === 'linux') return ['--x64'];
  if (spec.platform === 'darwin') return [`--${targetArch}`];
  return [];
}

function readVersion() {
  return JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).version;
}

async function assertBuildSourceUnchanged(expected) {
  const current = await readRepositoryBuildState(root);
  if (current.sourceFingerprint === expected.sourceFingerprint) return;
  throw new Error('Rel.AI source changed while the Electron package was being built. Re-run the build so the package includes the current source.');
}

function ensureTunnelClient(targetPlatform, architecture) {
  const manifestPath = path.join(root, 'vendor', 'tunnel-client', 'manifest.json');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  const platformManifest = manifest.platforms?.[targetPlatform];
  const spec = platformManifest?.architectures?.[architecture] || platformManifest;
  if (!spec?.file) throw new Error(`Unsupported tunnel-client platform/architecture: ${targetPlatform}/${architecture}`);
  const executable = path.join(root, 'vendor', 'tunnel-client', targetPlatform, spec.file);
  const valid = fs.existsSync(executable) && (() => {
    const stat = fs.statSync(executable);
    if (!stat.isFile() || stat.size !== Number(spec.size)) return false;
    const sha256 = crypto.createHash('sha256').update(fs.readFileSync(executable)).digest('hex');
    return sha256 === String(spec.sha256).toLowerCase();
  })();
  if (valid) return;
  console.log(`[electron-package] OpenAI tunnel-client is missing or stale for ${targetPlatform}; fetching the pinned ${manifest.version} artifact.`);
  runNode('OpenAI tunnel-client fetch', fetchTunnelClient, [], {
    env: { ...platformEnvironment, TUNNEL_CLIENT_PLATFORMS: targetPlatform, REL_AI_TARGET_ARCH: architecture }
  });
}

function ensureZoekt(targetPlatform, architecture) {
  const manifestPath = path.join(root, 'vendor', 'zoekt', 'manifest.json');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  const platformManifest = manifest.platforms?.[targetPlatform];
  const spec = platformManifest?.architectures?.[architecture] || platformManifest;
  if (!spec?.search?.file || !spec?.index?.file) {
    throw new Error(`Unsupported Zoekt platform/architecture: ${targetPlatform}/${architecture}`);
  }

  const valid = ['search', 'index'].every(key => {
    const artifact = spec[key];
    const file = path.join(root, 'vendor', 'zoekt', targetPlatform, artifact.file);
    if (!fs.existsSync(file) || fs.statSync(file).size !== Number(artifact.size)) return false;
    const sha256 = crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
    return sha256 === String(artifact.sha256).toLowerCase();
  });
  if (valid) return;

  console.log(`[electron-package] Zoekt binaries are missing or stale for ${targetPlatform}/${architecture}; building the pinned ${manifest.upstream.commit} source.`);
  const env = { ...platformEnvironment, ZOEKT_PLATFORMS: targetPlatform, REL_AI_TARGET_ARCH: architecture };
  const command = process.platform === 'win32' ? 'pwsh' : 'bash';
  const args = process.platform === 'win32'
    ? ['-NoProfile', '-File', path.join(root, 'scripts', 'fetch-zoekt.ps1')]
    : [path.join(root, 'scripts', 'fetch-zoekt.sh')];
  runExecutable('Zoekt seed build', command, args, { env });
}

function packageBin(packageRoot, binName) {
  const manifestPath = path.join(packageRoot, 'package.json');
  let manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  } catch (error) {
    throw new Error(`Required package is unavailable: ${path.relative(root, manifestPath)}. Run npm install in the appropriate package directory.`, { cause: error });
  }
  const relativeBin = typeof manifest.bin === 'string' ? manifest.bin : manifest.bin?.[binName];
  if (!relativeBin) throw new Error(`${manifest.name || packageRoot} does not declare the ${binName} CLI.`);
  const cliPath = path.resolve(packageRoot, relativeBin);
  if (!fs.existsSync(cliPath)) throw new Error(`Required CLI is missing: ${path.relative(root, cliPath)}.`);
  return cliPath;
}

function removeDirectory(directory) {
  if (!fs.existsSync(directory)) return;
  fs.rmSync(directory, {
    recursive: true,
    force: true,
    maxRetries: process.platform === 'win32' ? 10 : 2,
    retryDelay: 250
  });
}

function runNode(label, script, args = [], options = {}) {
  runExecutable(label, process.execPath, [script, ...args], options);
}

function runExecutable(label, executable, args = [], options = {}) {
  const result = spawnSync(executable, args, {
    cwd: options.cwd || root,
    env: options.env || process.env,
    stdio: 'inherit',
    windowsHide: true
  });
  if (result.error) throw new Error(`${label} could not start: ${result.error.message}`, { cause: result.error });
  if (result.signal) throw new Error(`${label} was terminated by ${result.signal}.`);
  if (result.status !== 0) throw new Error(`${label} failed with exit code ${result.status || 1}.`);
}

function finishStaging(stagingRoot, completed) {
  if (completed) {
    removeDirectory(stagingRoot);
  } else {
    console.error(`[electron-package] Release staging preserved for diagnostics: ${stagingRoot}`);
  }
}

function formatDuration(milliseconds) {
  return `${(Number(milliseconds) / 1000).toFixed(1)}s`;
}

function messageOf(error) {
  return error instanceof Error ? error.message : String(error || 'Unknown error');
}
