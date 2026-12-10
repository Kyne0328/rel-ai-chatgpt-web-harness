import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { appendEditBudget, matchExactUtf16, projectBatchEditShape } from '../src/bridge/exactReplaceProjection.js';
import { BATCH_RESULT_COMPACT_THRESHOLD, MAX_BATCH_EDITS, MAX_BATCH_INPUT_BYTES,
  MAX_BATCH_REPLACEMENTS, MAX_BATCH_SNAPSHOT_BYTES } from '../src/editLimits.js';

assert.deepEqual(matchExactUtf16('aa','aaa',1), { count:1,firstStarts:[0],selected:{start:0,end:2} });
assert.deepEqual(matchExactUtf16('aa','aaa',2), { count:1,firstStarts:[0],selected:null });
assert.deepEqual(matchExactUtf16('雪','雪\r\n雪',2), { count:2,firstStarts:[0,3],selected:{start:3,end:4} });
const split = 'x'.repeat(4095) + '𠐀\ud800𠐀';
assert.deepEqual(matchExactUtf16('𠐀',split,2),{count:2,firstStarts:[4095,4098],selected:{start:4098,end:4100}});
assert.deepEqual(matchExactUtf16('\ud800',split,2),{count:1,firstStarts:[4097],selected:null});
assert.deepEqual(matchExactUtf16('a','banana',1e50),{count:3,firstStarts:[1,3,5],selected:null});
const large = 'a'.repeat(4*1024*1024) + 'b';
assert.deepEqual(matchExactUtf16('ab',large),{count:1,firstStarts:[large.length-2],selected:{start:large.length-2,end:large.length}});
console.log('Exact replacement streams UTF-16 without a total source limit, preserving stock spans and occurrence.');

for (const [rows, shape] of [[0,'empty'],[BATCH_RESULT_COMPACT_THRESHOLD,'detailed'],
  [BATCH_RESULT_COMPACT_THRESHOLD+1,'compact'],[MAX_BATCH_EDITS,'compact'],[MAX_BATCH_EDITS+1,'too-many']]) {
  assert.equal(projectBatchEditShape(rows,MAX_BATCH_EDITS,BATCH_RESULT_COMPACT_THRESHOLD),shape);
}
for (const limit of [MAX_BATCH_INPUT_BYTES, MAX_BATCH_REPLACEMENTS, MAX_BATCH_SNAPSHOT_BYTES]) {
  for (const [used, observed] of [[0,limit],[limit-1,1],[limit-1,2],[100,2**54],[0,0]]) {
    const total = used + observed;
    assert.deepEqual(appendEditBudget(used,observed,limit),{total,exceeded:total>limit});
  }
}
assert.throws(() => appendEditBudget(0,NaN,MAX_BATCH_REPLACEMENTS),{code:'EXACT_REPLACE_PROJECTION_UNAVAILABLE'});
const temp = fs.mkdtempSync(path.join(os.tmpdir(),'relai-edit-budget-no-module-'));
try {
  const bridge = path.join(temp,'src','bridge');
  fs.mkdirSync(bridge,{recursive:true});
  fs.writeFileSync(path.join(temp,'package.json'),'{"type":"module"}');
  for (const file of ['exactReplaceProjection.js','packagedProjection.js']) {
    fs.copyFileSync(new URL('../src/bridge/'+file,import.meta.url),path.join(bridge,file));
  }
  const missing = await import(pathToFileURL(path.join(bridge,'exactReplaceProjection.js')));
  assert.throws(() => missing.projectBatchEditShape(1,100,20),{code:'EXACT_REPLACE_PROJECTION_UNAVAILABLE'});
} finally { fs.rmSync(temp,{recursive:true,force:true}); }
console.log('Canonical structured Edit preflight: exact bounds, overflow observations, compaction and missing-module refusal passed.');
