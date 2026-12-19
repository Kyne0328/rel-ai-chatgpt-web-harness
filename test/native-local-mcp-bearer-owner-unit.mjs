// A deliberately inert fixture ABI can return an impossible state or trap
// once. Never put these fixture bytes in an application or package stage.
import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

function leb(value) {
  const bytes = [];
  do {
    const byte = value & 127;
    value >>>= 7;
    bytes.push(byte | (value ? 128 : 0));
  } while (value);
  return bytes;
}

function fixture(version, fault) {
  const section = (id, body) => [id,...leb(body.length),...body];
  const name = text => [text.length,...Buffer.from(text)];
  const fn = (label,index) => [...name(label),0,index];
  const global = (label,index) => [...name(label),3,index];
  const preamble = [0,97,115,109,1,0,0,0];
  const body = instructions => [instructions.length + 2,0,...instructions,0x0b];
  return Buffer.from([
    ...preamble,
    ...section(1,[2,0x60,0,1,0x7f,0x60,2,0x7f,0x7f,1,0x7f]),
    ...section(3,[5,0,0,0,1,1]),
    ...section(5,[1,1,1,1]),
    ...section(6,[3,0x7f,0,0x41,0,0x0b,0x7f,0,0x41,0,0x0b,0x7f,1,0x41,0,0x0b]),
    ...section(7,[8,...fn('abi_version',0),...fn('token_ptr',1),...fn('offer_ptr',2),
      ...fn('begin',3),...fn('feed',4),...name('memory'),2,0,...global('__data_end',0),...global('__heap_base',1)]),
    ...section(10,[5,...body([0x41,version]),...body([0x41,8]),...body([0x41,0x80,0x80,0x01]),
      ...body([0x20,1,0x45,0x04,0x7f,0x41,0,0x05,0x41,2,0x0b]),
      // On the first feed return an impossible state or trap. An erroneous
      // retry would return the public admit tag, so a repeated denial proves
      // the selected closure discarded the faulty runtime permanently.
      ...body([0x23,2,0x45,0x04,0x7f,0x41,1,0x24,2,
        ...(fault === 'trap' ? [0x00] : [0x41,9]),0x05,0x41,1,0x0b])
    ])
  ]);
}

const root = fs.mkdtempSync(path.join(os.tmpdir(),'relai-bearer-unit-'));
try {
  for (const relative of ['src/core/nativeConfiguredLocalBearer.js','src/bridge/packagedProjection.js']) {
    const target = path.join(root,relative);
    fs.mkdirSync(path.dirname(target),{recursive:true});
    fs.copyFileSync(new URL('../' + relative,import.meta.url),target);
  }
  fs.writeFileSync(path.join(root,'package.json'),'{"type":"module"}');
  const asset = path.join(root,'bin/relai-native/local-mcp-bearer/project.wasm');
  fs.mkdirSync(path.dirname(asset),{recursive:true});
  const relative = 'src/core/nativeConfiguredLocalBearer.js';
  const {createNativeConfiguredLocalBearerVerifier:create} = await import(pathToFileURL(path.join(root,relative)).href);
  const token = randomBytes(32).toString('base64url');
  const error = {message:'Installed local MCP bearer owner unavailable.'};

  for (const kind of ['wrong-abi','trap','invalid-result']) {
    const bytes = fixture(kind === 'wrong-abi' ? 2 : 1,kind);
    assert(WebAssembly.validate(bytes),'inert fixture must have a structurally valid Wasm module');
    fs.writeFileSync(asset,bytes);
    const digest = createHash('sha256').update(bytes).digest('hex');
    if (kind === 'wrong-abi') {
      assert.throws(()=>create(token,digest),error);
      continue;
    }
    const raw = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;
    if (kind === 'trap') assert.throws(()=>raw.feed(1,8),WebAssembly.RuntimeError);
    else assert.equal(raw.feed(1,8),9);
    assert.equal(raw.feed(1,8),1,'the inert owner must be able to accept if incorrectly retried');
    const authorize = create(token,digest);
    assert.throws(()=>authorize('Bearer ' + token),error);
    assert.throws(()=>authorize('Bearer ' + token),error);
  }
  console.log('Installed local MCP bearer malformed ABI, trap, and impossible decision fail closed.');
} finally {
  fs.rmSync(root,{recursive:true,force:true});
}
