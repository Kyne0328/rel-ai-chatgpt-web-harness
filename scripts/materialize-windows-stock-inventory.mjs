#!/usr/bin/env node
// Materialize the audited Windows migration receipt without a network call.
import { createHash } from 'node:crypto';
import { readFile, writeFile } from 'node:fs/promises';
import { gunzipSync } from 'node:zlib';
import { resolve } from 'node:path';

const stock = new URL('../vendor/windows-stock/', import.meta.url);
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

async function materialize(output) {
  const { schemaVersion, source, inventory, evidence } = JSON.parse(
    await readFile(new URL('manifest.json', stock), 'utf8')
  );
  if (schemaVersion !== 1 || source.releaseTag !== '1.2.0' ||
      inventory.gzipFile !== 'windows-stock-1.2.0-inventory.json.gz' ||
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
  if (record.schemaVersion !== 1 || record.producerCommit !== evidence.producerCommit ||
      Object.keys(source).some(key => record.source?.[key] !== source[key]) ||
      record.files?.length !== inventory.fileCount ||
      record.directories?.length !== inventory.directoryCount) {
    throw new Error('The stock Windows inventory provenance does not match the manifest.');
  }
  await writeFile(resolve(output), raw, { flag: 'wx' });
  process.stdout.write(`RELAI_WINDOWS_STOCK_INVENTORY_MATERIALIZED=${inventory.jsonSha256}\n`);
}

if (process.argv.length !== 3) {
  process.stderr.write('Usage: node scripts/materialize-windows-stock-inventory.mjs <new-output-file>\n');
  process.exitCode = 2;
} else {
  try {
    await materialize(process.argv[2]);
  } catch (error) {
    process.stderr.write(`Windows stock inventory: ${error.message}\n`);
    process.exitCode = 1;
  }
}
