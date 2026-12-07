import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { compilePackagedRuntimeTypeScript } from '../scripts/packaged-runtime-ts.mjs';

const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-runtime-ts-negative-'));

try {
  const cases = [
    ['export { n } from "./missing.ts";', /missing staged TypeScript module/],
    ['await import("./good." + "ts");', /unresolved computed import/],
    ['await import("./good.t%73");', /encoded TypeScript module selector/],
    ['export { n } from "./good";', /extensionless TypeScript module selector/],
    ['export { n } from "./good.js";', /missing JavaScript sibling/],
    ['new URL("./missing.ts", import.meta.url);', /missing staged TypeScript module/],
    ['export { n } from "../types/secret.d.ts";', /missing staged TypeScript module/],
  ];
  for (const [entry, expected] of cases) {
    const root = fs.mkdtempSync(path.join(temp, 'case-'));
    const src = path.join(root, 'src');
    fs.mkdirSync(src);
    fs.writeFileSync(path.join(src, 'entry.js'), entry);
    fs.writeFileSync(path.join(src, 'good.ts'), 'export const n: number = 1;');
    assert.throws(() => compilePackagedRuntimeTypeScript(root), expected);
    assert.deepEqual(fs.readdirSync(src).sort(), ['entry.js', 'good.ts']);
    assert.equal(fs.readFileSync(path.join(src, 'entry.js'), 'utf8'), entry);
  }
  const root = fs.mkdtempSync(path.join(temp, 'collision-'));
  const src = path.join(root, 'src');
  fs.mkdirSync(src);
  fs.writeFileSync(path.join(src, 'good.ts'), 'export const n: number = 1;');
  fs.writeFileSync(path.join(src, 'good.runtime.js'), 'export const n = 23;');
  assert.throws(() => compilePackagedRuntimeTypeScript(root), /emitted module would collide/);
  assert.equal(fs.readFileSync(path.join(src, 'good.runtime.js'), 'utf8'), 'export const n = 23;');
  console.log('8 invalid staging cases fail before writing any output');
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}
