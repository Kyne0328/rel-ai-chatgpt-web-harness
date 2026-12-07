import assert from 'node:assert/strict';
import { matchExactUtf16 } from '../src/bridge/exactReplaceProjection.js';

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
