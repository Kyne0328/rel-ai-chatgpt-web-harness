#!/usr/bin/env node
// Materialize the audited Windows migration receipt without a network call.
import { createHash } from 'node:crypto';
import { readFile, writeFile } from 'node:fs/promises';
import { gunzipSync } from 'node:zlib';
import { resolve } from 'node:path';

const stock = new URL('../vendor/windows-stock/', import.meta.url);
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

async function materialize(output, version) {
  const current = version === '1.3.0';
  const manifest = JSON.parse(await readFile(new URL(
    current ? 'electron-1.3.0-inventory-manifest.json' : 'manifest.json', stock), 'utf8'));
  const { schemaVersion, inventory, evidence } = manifest;
  let source = manifest.source;
  if (current) {
    if (manifest.sourceManifest !== 'electron-1.3.0-source.json') throw new Error('Missing current stock source pin.');
    const { schemaVersion: sourceVersion, repository, ...fields } = JSON.parse(
      await readFile(new URL('electron-1.3.0-source.json', stock), 'utf8'));
    if (sourceVersion !== 1 || repository !== 'Kyne0328/rel-ai-chatgpt-web-harness') {
      throw new Error('Invalid current stock source pin.');
    }
    source = fields;
  }
  if (schemaVersion !== 1 || source.releaseTag !== version ||
      inventory.gzipFile !== `windows-stock-${version}-inventory.json.gz` ||
      !Number.isSafeInteger(inventory.jsonBytes) || inventory.jsonBytes < 1 ||
      inventory.jsonBytes > 4_000_000) {
    throw new Error('Unsupported stock Windows inventory manifest.');
  }
  const compressed = await readFile(new URL(inventory.gzipFile, stock));
  if (compressed.length !== inventory.gzipBytes || sha256(compressed) !== inventory.gzipSha256) {
    throw new Error('The compressed stock Windows inventory failed its integrity check.');
  }
  const raw = gunzipSync(compressed, { maxOutputLength: inventory.jsonBytes });
  if (raw.length !== inventory.jsonBytes || sha256(raw) !== inventory.jsonSha256) {
    throw new Error('The stock Windows inventory failed its byte-for-byte integrity check.');
  }
  const record = JSON.parse(raw);
  if (record.schemaVersion !== (current ? 2 : 1) || record.producerCommit !== evidence.producerCommit ||
      (current && (record.producerRunId !== String(evidence.runId) ||
        record.evidencePurpose !== 'observation-only-not-admitted-for-migration')) ||
      Object.keys(source).some(key => record.source?.[key] !== source[key]) ||
      record.files?.length !== inventory.fileCount ||
      record.directories?.length !== inventory.directoryCount) {
    throw new Error('The stock Windows inventory provenance does not match the manifest.');
  }
  await writeFile(resolve(output), raw, { flag: 'wx' });
  process.stdout.write(`RELAI_WINDOWS_STOCK_INVENTORY_MATERIALIZED=${inventory.jsonSha256}\n`);
}

const [output, flag, version = '1.2.0'] = process.argv.slice(2);
if (!output || (process.argv.length !== 3 &&
      (process.argv.length !== 5 || flag !== '--stock-release' || !['1.2.0', '1.3.0'].includes(version)))) {
  process.stderr.write('Usage: node scripts/materialize-windows-stock-inventory.mjs <new-output-file> [--stock-release 1.2.0|1.3.0]\n');
  process.exitCode = 2;
} else {
  try {
    await materialize(output, version);
  } catch (error) {
    process.stderr.write(`Windows stock inventory: ${error.message}\n`);
    process.exitCode = 1;
  }
}
