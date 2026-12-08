// Install the release archive with lock-verified local dependencies, then test its real npm launcher.
// Usage: node test/linux-stdio-release-acceptance.mjs TARBALL TAR_SHA256 HELPER_SHA256 NPM_CLI NPM_CACHE
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { checkInstalledConfiguredSourceRead } from './helpers/installed-configured-source-read.mjs';
import { checkInstalledProjectSkillRead } from './helpers/installed-project-skill-read.mjs';
import { checkInstalledSingleRead } from './helpers/installed-single-read.mjs';
import { checkInstalledDirectoryRead } from './helpers/installed-directory-read.mjs';
import { checkInstalledBatchRead } from './helpers/installed-batch-read.mjs';
import { checkInstalledArtifactRead } from './helpers/installed-artifact-read.mjs';
import { checkPackagedHttpSpill } from './helpers/installed-retained-output-http.mjs';

const [tarball, archiveSha, helperSha, npmCli, cache, ...extra] = process.argv.slice(2);
assert(!extra.length && [tarball, npmCli, cache].every(v => v && path.isAbsolute(v))
  && [archiveSha, helperSha].every(v => /^[a-f0-9]{64}$/.test(v)),
'expected absolute archive, archive SHA-256, helper SHA-256, absolute npm CLI and prehydrated npm cache');
assert.equal(process.platform, 'linux'); assert.equal(process.arch, 'x64');
assert.equal(path.basename(npmCli), 'npm-cli.js');
const project = path.resolve(import.meta.dirname, '..');
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-linux-stdio-release-'));
const json = f => JSON.parse(fs.readFileSync(f, 'utf8'));
const env = { HOME:root, TMPDIR:root, PATH:path.dirname(process.execPath) + ':/usr/bin:/bin', LC_ALL:'C',
  npm_config_offline:'true', npm_config_update_notifier:'false', npm_config_audit:'false', npm_config_fund:'false',
  npm_config_userconfig:path.join(root,'user.npmrc'), npm_config_globalconfig:path.join(root,'global.npmrc') };
function run(exe, args, cwd, timeout, extraEnv = {}) {
  const r = spawnSync(exe, args, { cwd, env:{ ...env, ...extraEnv }, timeout, encoding:'utf8', maxBuffer:2*1024*1024 });
  if (r.error) throw r.error;
  assert.equal(r.status, 0, r.stderr.slice(-2000) || `child did not finish: ${path.basename(exe)}`);
  return r.stdout;
}
async function digest(file, algorithm, encoding) {
  const hash = createHash(algorithm);
  for await (const bytes of fs.createReadStream(file)) hash.update(bytes);
  return hash.digest(encoding);
}
function archiveManifest(file) {
  return JSON.parse(run('/usr/bin/tar', ['-xOzf', file, 'package/package.json'], root, 30000));
}

try {
  const install = path.join(root, 'prefix'), archive = path.join(root, 'release.tgz');
  fs.mkdirSync(install, { mode:0o700 });
  fs.copyFileSync(tarball, archive, fs.constants.COPYFILE_EXCL);
  assert.equal(await digest(archive, 'sha256', 'hex'), archiveSha, 'release archive digest mismatch');
  const packed = archiveManifest(archive), manifest = json(path.join(project, 'package.json'));
  assert.equal(packed.name, 'rel-ai-mcp'); assert.equal(packed.version, manifest.version);
  const lock = json(path.join(project, 'package-lock.json')).packages;
  const bundled = new Set(packed.bundleDependencies);
  const pending = new Set(Object.keys(packed.dependencies).filter(name => !bundled.has(name)));
  const dependencies = { [packed.name]:'file:' + archive };
  let n = 0;
  for (const name of pending) {
    const row = lock['node_modules/' + name];
    assert(row && /^sha512-[A-Za-z0-9+/]{86}==$/.test(row.integrity), `missing SHA-512 lock entry for ${name}`);
    assert.equal(new URL(row.resolved).origin, 'https://registry.npmjs.org');
    const key = Buffer.from(row.integrity.slice(7), 'base64').toString('hex');
    const local = path.join(root, `locked-${++n}.tgz`);
    fs.copyFileSync(path.join(cache, '_cacache', 'content-v2', 'sha512', key.slice(0,2), key.slice(2,4), key.slice(4)), local, fs.constants.COPYFILE_EXCL);
    assert.equal(await digest(local, 'sha512', 'hex'), key, `npm input digest mismatch: ${name}`);
    const member = archiveManifest(local);
    assert.equal(member.name, name); assert.equal(member.version, row.version);
    dependencies[name] = 'file:' + local;
    for (const child of Object.keys({ ...row.dependencies, ...row.peerDependencies })) {
      if (row.optionalDependencies?.[child] || row.peerDependenciesMeta?.[child]?.optional) continue;
      // The current unbundled graph is flat. Never substitute a top-level tarball for a nested lock entry.
      assert(!lock[`node_modules/${name}/node_modules/${child}`], `nested runtime dependency needs explicit fixture support: ${child}`);
      pending.add(child);
    }
  }
  assert(pending.has('dompurify') && manifest.overrides.dompurify === lock['node_modules/dompurify'].version,
    'fixture must preserve production DOMPurify override');
  fs.writeFileSync(path.join(install, 'package.json'), JSON.stringify({
    name:'relai-linux-stdio-gate', private:true, version:'1.0.0', dependencies, overrides:{ dompurify:'$dompurify' }
  }), { mode:0o600, flag:'wx' });
  run(process.execPath, [npmCli, 'install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund',
    '--omit=dev', '--omit=optional', '--prefix', install, '--cache', path.join(root,'npm-cache')], install, 120000);
  const receipt = JSON.parse(run(process.execPath, [path.join(import.meta.dirname, 'installed-read-acceptance.mjs'),
    install, archive, archiveSha, helperSha], root, 90000, { REL_AI_ACCEPTANCE_REPLAY_COVERAGE:'1' }));
  assert.equal(receipt.status, 'pass'); assert.equal(receipt.packageSha256, archiveSha);
  assert.equal(receipt.helperSha256, helperSha); assert.equal(receipt.legacyVerifierCallsChecked, true);
  receipt.artifactRead = await checkInstalledArtifactRead({install, root, helperSha});
  receipt.batchRead = await checkInstalledBatchRead({install, root, helperSha});
  receipt.directoryRead = await checkInstalledDirectoryRead({install, root, helperSha});
  receipt.singleRead = await checkInstalledSingleRead({install, root, helperSha});
  receipt.projectSkillRead = await checkInstalledProjectSkillRead({install, root, helperSha});
  receipt.configuredSourceRead = await checkInstalledConfiguredSourceRead({install, root, helperSha});
  // Exercise the same installed artifact through its authenticated loopback
  // HTTP entry point too. This does not start or simulate a live tunnel.
  receipt.retainedOutputHttp = await checkPackagedHttpSpill(path.join(install, 'node_modules', 'rel-ai-mcp'), {includeBatch:true,includeSingle:true,includeSources:true});
  console.log(JSON.stringify(receipt));
} finally {
  fs.rmSync(root, { recursive:true, force:true });
}
