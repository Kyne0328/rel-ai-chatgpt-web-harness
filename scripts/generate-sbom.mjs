import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { runNpm } from './npm-cli.mjs';
import { BUNDLE_INVENTORY_NAME, RENDERER_REFERENCE, verifyBundleInventory } from './dashboard-bundle-inventory.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const output = path.join(root, 'dist', 'sbom.cdx.json');
const limit = 32 * 1024 * 1024;

function platformArtifacts(platforms) {
  const results = [];
  for (const [platform, platformSpec] of Object.entries(platforms || {})) {
    if (platformSpec.architectures) {
      for (const [arch, artifact] of Object.entries(platformSpec.architectures)) {
        results.push({ platform, arch, artifact });
      }
    } else {
      results.push({ platform, arch: normalizeManifestArch(platformSpec.architecture || 'x64'), artifact: platformSpec });
    }
  }
  return results;
}

function zoektArtifacts(manifest) {
  const results = [];
  for (const [platform, platformSpec] of Object.entries(manifest.platforms || {})) {
    const variants = platformSpec.architectures ? Object.entries(platformSpec.architectures) : [[normalizeManifestArch(platformSpec.architecture || 'x64'), platformSpec]];
    for (const [declaredArch, spec] of variants) {
      const arch = normalizeManifestArch(declaredArch || spec.architecture);
      for (const role of ['search', 'index']) {
        if (spec[role]) results.push({ platform, arch, role, artifact: spec[role] });
      }
    }
  }
  return results;
}

function normalizeManifestArch(value) {
  const arch = String(value || '').trim().toLowerCase();
  if (arch === 'amd64') return 'x64';
  if (arch === 'aarch64') return 'arm64';
  return arch || 'x64';
}

// Check the output against the unmodified manifest pins, not against the
// Rust producer's component list. No CycloneDX rows are composed here.
function verifyNativeInventory(byReference, dependencies, rootReference, { tunnel, zoekt, windows }) {
  const roots = new Set(dependencies.find(row => row.ref === rootReference)?.dependsOn);
  const requireBinary = (reference, digest) => {
    const item = byReference.get(reference);
    if (item?.type !== 'application' || !roots.has(reference) || !/^[a-f0-9]{64}$/.test(digest)
        || item.hashes?.length !== 1 || item.hashes[0]?.alg !== 'SHA-256' || item.hashes[0].content !== digest) {
      throw new Error('SBOM is missing shipped binary or has an incorrect digest: ' + reference);
    }
  };
  for (const { platform, arch, artifact } of platformArtifacts(tunnel.platforms)) {
    requireBinary('pkg:generic/openai-tunnel-client@' + tunnel.version +
      '?arch=' + encodeURIComponent(arch) + '&os=' + encodeURIComponent(platform), artifact.sha256);
  }
  for (const { platform, arch, role, artifact } of zoektArtifacts(zoekt)) {
    requireBinary('pkg:generic/sourcegraph-zoekt@' + zoekt.upstream.commit +
      '?arch=' + encodeURIComponent(arch) + '&os=' + encodeURIComponent(platform) + '&role=' + role, artifact.sha256);
  }
  const helper = 'rel.ai:windows-process-job-host:sha256:' + windows.binarySha256;
  requireBinary(helper, windows.binarySha256);
  const version = windows.provenance.companion.runtime;
  const runtime = 'pkg:generic/dotnet-nativeaot@' + encodeURIComponent(version) + '?arch=x64&os=windows';
  const library = byReference.get(runtime);
  if (library?.type !== 'library' || library.version !== version || library.hashes !== undefined
      || library.properties?.find(p => p.name === 'rel.ai.bundledIn')?.value !== helper
      || !dependencies.find(row => row.ref === helper)?.dependsOn?.includes(runtime) || roots.has(runtime)) {
    throw new Error('SBOM must identify the NativeAOT runtime bundled in the Windows process-job host.');
  }
}

function assertShippedInventory(document, { rootLock, electronLock, bundleInventory, native }) {
  const components = document.components || [];
  const byReference = new Map(components.map(component => [component['bom-ref'], component]));
  const rootReference = document.metadata?.component?.['bom-ref'];
  if (!rootReference || byReference.size !== components.length) throw new Error('SBOM references are absent or duplicated.');
  byReference.set(rootReference, document.metadata.component);
  for (const dependency of document.dependencies || []) {
    if (!byReference.has(dependency.ref) || (dependency.dependsOn || []).some(ref => !byReference.has(ref))) {
      throw new Error(`SBOM has a dangling dependency reference: ${dependency.ref}`);
    }
  }
  for (const [name, lock] of [['electron', electronLock], ['electron-updater', electronLock], ['react', rootLock], ['react-dom', rootLock]]) {
    const version = lock.packages?.[`node_modules/${name}`]?.version;
    if (!version || !components.some(component => component.name === name && component.version === version)) {
      throw new Error(`SBOM is missing shipped ${name}@${version || 'unresolved'}.`);
    }
  }
  for (const component of bundleInventory.components) {
    if (!byReference.has(component['bom-ref'])) throw new Error(`SBOM is missing shipped component: ${component['bom-ref']}`);
  }
  verifyNativeInventory(byReference, document.dependencies, rootReference, native);
  return { components: components.length, dependencies: document.dependencies.length };
}

function npmRuntimeGraph(cwd) {
  const result = runNpm(['sbom', '--sbom-format', 'cyclonedx', '--omit', 'dev', '--package-lock-only', '--offline'], {
    cwd, encoding: 'utf8', maxBuffer: limit
  });
  if (result.error || result.signal || result.status !== 0) {
    throw new Error(`npm sbom failed: ${result.error?.message || result.stderr || result.signal || result.status}`);
  }
  return JSON.parse(result.stdout);
}

// Inputs are the pinned npm graphs and verified inventory facts, never a
// caller-selected command or output path. Rust owns the graph and its bytes.
function composeShippedSbom({ root: rootGraph, desktop, renderer, native, electronVersion }) {
  const input = Buffer.from(JSON.stringify({
    root: rootGraph, desktop, renderer, rendererReference: RENDERER_REFERENCE, native, electronVersion
  }));
  if (input.length > limit) throw new Error('SBOM input exceeds 32 MiB.');
  const result = spawnSync('cargo', [
    '+1.95.0', 'run', '--quiet', '--release', '--locked', '--offline',
    '--manifest-path', 'crates/relai-appimage-feed/Cargo.toml', '--', '--shipped-sbom'
  ], { cwd: root, input, maxBuffer: limit, windowsHide: true });
  if (result.error || result.signal || result.status !== 0) {
    throw new Error(`Rust shipped SBOM assembly failed: ${result.error?.message || result.stderr?.toString().trim() || result.signal || result.status}`);
  }
  return { document: JSON.parse(result.stdout), bytes: result.stdout };
}

function verifiedShippedSbom() {
  const declaredVersion = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).packageManager.split('@').at(-1);
  const version = runNpm(['--version'], { cwd: root, encoding: 'utf8' });
  if (version.status !== 0 || version.stdout.trim() !== declaredVersion) {
    throw new Error(`Generate the shipped SBOM through declared npm ${declaredVersion}; resolved ${version.stdout?.trim() || 'unavailable'}.`);
  }
  const readJson = relative => JSON.parse(fs.readFileSync(path.join(root, relative), 'utf8'));
  const rootLock = readJson('package-lock.json');
  const electronLock = readJson('electron/package-lock.json');
  const publicRoot = path.join(root, 'public');
  const bundleInventory = verifyBundleInventory(publicRoot, readJson(`public/${BUNDLE_INVENTORY_NAME}`));
  const electronVersion = electronLock.packages?.['node_modules/electron']?.version;
  if (!electronVersion) throw new Error('Electron distribution version is unresolved.');
  const native = {
    tunnel: readJson('vendor/tunnel-client/manifest.json'),
    zoekt: readJson('vendor/zoekt/manifest.json'),
    windows: readJson('src/windows-process-job-host.manifest.json')
  };
  const result = composeShippedSbom({
    root: npmRuntimeGraph(root), desktop: npmRuntimeGraph(path.join(root, 'electron')),
    renderer: bundleInventory, native, electronVersion
  });
  assertShippedInventory(result.document, { rootLock, electronLock, bundleInventory, native });
  return result;
}

function assembleShippedSbom() {
  return verifiedShippedSbom().document;
}

function generateSbom() {
  const { document, bytes } = verifiedShippedSbom();
  console.log(`RELAI_SHIPPED_SBOM=rust components=${document.components.length} dependencies=${document.dependencies.length}`);
  if (process.argv.includes('--check')) {
    console.log(`Verified shipped SBOM: ${document.components.length} components with desktop runtime, updater, renderer, and native inventory.`);
    return;
  }
  fs.mkdirSync(path.dirname(output), { recursive: true });
  fs.writeFileSync(output, bytes);
  console.log(`Generated ${path.relative(root, output)} with ${document.components.length} shipped components.`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { generateSbom(); } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

export { assembleShippedSbom, assertShippedInventory, composeShippedSbom };
