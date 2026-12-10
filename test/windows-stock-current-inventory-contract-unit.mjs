import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const read = path => readFile(new URL(path, import.meta.url), 'utf8');
const current = JSON.parse(await read('../vendor/windows-stock/electron-1.3.0-source.json'));
assert.deepEqual(current, {
  schemaVersion: 1, repository: 'Kyne0328/rel-ai-chatgpt-web-harness',
  releaseTag: '1.3.0', tagCommit: 'd3fe775b8f61d858c6e205fba970bc4a21f43376',
  asset: 'Rel.AI-MCP-Setup-1.3.0.exe', assetId: 778100891, byteLength: 191726413,
  sha256: 'e14aae08369a119055107c03d40606c7913774e2ce95753a026225dd904c5928'
});
const historical = JSON.parse(await read('../vendor/windows-stock/manifest.json'));
assert.equal(historical.source.releaseTag, '1.2.0');
assert.equal(historical.inventory.jsonSha256, 'c07c671720ae07946f6e9cf2b6281032598bf10c3471fd19b46d977011988c2e');

const workflow = await read('../.github/workflows/rust-native-windows-stock-inventory.yml');
const collector = await read('../scripts/collect-windows-stock-inventory.ps1');
assert.match(workflow, /strategy:\s*\n\s+fail-fast: false\s*\n\s+matrix:\s*\n\s+include:\s*\n\s+- stock_tag: '1\.2\.0'[\s\S]*?- stock_tag: '1\.3\.0'/);
assert.match(workflow, /native ownership check\s*\n\s+if: matrix\.stock_tag == '1\.2\.0'/,
  'new observation is not an admitted migration inventory');
assert.match(workflow, /windows-stock-\$\{\{ matrix\.stock_tag \}\}-inventory\.json\.sha256/);
assert.doesNotMatch(workflow, /path:.*(?:\.exe|\*)/, 'do not upload an installer or a work directory');
assert.match(collector, /GITHUB_WORKFLOW_REF -cne \$caller/);
assert.match(collector, /RUNNER_ENVIRONMENT -cne 'github-hosted'/);
assert.match(collector, /git ls-remote --refs[\s\S]+?-cne \("\$tagCommit"/,
  'prove the pinned release tag still refers to the exact source');
assert.match(collector, /\(Get-Item -LiteralPath \$installer\)\.Length -ne \$bytes -or \(Get-Sha \$installer\) -cne \$sha[\s\S]*?Start-Process -FilePath \$installer -ArgumentList @\('\/S', '\/currentuser'\)/);
assert.equal([...collector.matchAll(/\bStart-Process\b/g)].length, 1, 'never launch the app or its old uninstaller');
assert.match(collector, /\$id = \$user64\[0\]/, 'observe current registry identity instead of assuming the old GUID');
assert.match(collector, /MachineHive|machineHive/);
assert.match(collector, /evidencePurpose.*observation-only-not-admitted-for-migration/);
assert.match(collector, /FileAttributes\]::ReparsePoint/);
assert.doesNotMatch(collector, /\b(?:Remove-Item|Remove-Directory|Invoke-Expression)\b/);
console.log('Current stock Windows provenance and observation-only workflow contract passed; no Windows install was run.');
