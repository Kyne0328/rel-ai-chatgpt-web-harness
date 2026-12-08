import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {createReadSelection,selectReadContent} from '../src/bridge/readSelection.js';

function oracle(text,range,budget) {
  const rows=text.match(/[^\n]*\n|[^\n]+$/gu)||[];
  if(text.endsWith('\n')) rows.push('');
  const totalLines=rows.length, first=range?.startLine||1, last=Math.min(range?.endLine||totalLines,totalLines);
  const selected=range?rows.slice(first-1,last).join(''):text;
  const clipped=Buffer.byteLength(selected)>budget;
  const content=clipped?Buffer.from(selected).subarray(0,budget).toString('utf8').replace(/�+$/u,''):selected;
  return {content,returnedBytes:Buffer.byteLength(content),totalLines,truncated:clipped,
    lineRange:range?{startLine:first,endLine:Math.max(first-1,last),totalLines}:null};
}
for(const text of ['', '\n', 'a\r\nb\n\n', '\ufeff\0🐦\n�', 'x'.repeat(16383)+'🦋\n', '�'.repeat(33000)+'z']) {
  for(const r of [null,{startLine:1},{startLine:2,endLine:2},{startLine:99,endLine:99}]) {
    for(const n of [0,1,3,4,1000.5,65536,200000]) {
      assert.deepEqual(selectReadContent(text,r,n),oracle(text,r,n));
    }
  }
}
// Distinct overlapping streamed reads cannot share selection state. Chunking
// may split a scalar; raw large-file budgets apply before lossy UTF-8 decode.
const a=createReadSelection({startLine:2,endLine:2},5), b=createReadSelection(null,1000);
a.feed(Buffer.from([97,10,0xe2]));b.feed(Buffer.from('a\n'));a.feed(Buffer.from([0x82,0xac,0xff,0xff,98]));b.feed(Buffer.from('b'));
assert.deepEqual(a.finish(undefined,true),{content:'€',returnedBytes:3,totalLines:2,truncated:true,lineRange:{startLine:2,endLine:2,totalLines:2}});
assert.deepEqual(b.finish(),oracle('a\nb',null,1000));
const d=fs.mkdtempSync(path.join(os.tmpdir(),'relai-missing-selection-'));
try {
  const bridge=path.join(d,'src','bridge');fs.mkdirSync(bridge,{recursive:true});
  fs.writeFileSync(path.join(d,'package.json'),'{"type":"module"}');
  for(const file of ['readSelection.js','packagedProjection.js'])fs.copyFileSync(new URL('../src/bridge/'+file,import.meta.url),path.join(bridge,file));
  const missing=await import(pathToFileURL(path.join(bridge,'readSelection.js')));
  assert.throws(()=>missing.selectReadContent('do not return me',null,1000),{message:'Read content selection unavailable.'});
} finally {fs.rmSync(d,{recursive:true,force:true});}
console.log('Mandatory Rust Read selection differential and fail-closed tests passed.');
