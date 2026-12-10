import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

// Five paths cannot enter the special descriptor batch. Both the ordinary npm
// package and helper-bearing package must use the same mandatory Rust selector.
export async function installedReadSelection({rpc,project}) {
  const prefix = 'x'.repeat(998);
  const cases = [
    ['window-crlf.txt',Buffer.from('\ufefffirst\r\nsecond\r\n'),{startLine:2,endLine:2},'second\r\n',3,false],
    ['window-split.txt',Buffer.from(prefix+'😀tail'),null,prefix,1,true],
    ['window-invalid.txt',Buffer.from([0xff,0x0a,0x61]),null,'�\na',2,false],
    ['window-empty.txt',Buffer.alloc(0),{startLine:9,endLine:9},'',0,false],
    ['window-eof.txt',Buffer.from('first\n'),{startLine:2,endLine:2},'',2,false]
  ];
  const large=Buffer.concat([Buffer.alloc(600*1024,0x78),Buffer.from('\nfinal�\n')]);
  const call = (id,args) => rpc(id,'tools/call',{name:'relai_read',arguments:{workspace:'acceptance',guidanceMode:'none',maxBytes:1000,...args}});
  for (const [name,raw] of cases) fs.writeFileSync(path.join(project,name),raw);
  fs.writeFileSync(path.join(project,'window-stream.txt'),large);
  const req = cases.map(([name])=>name);
  const ranges = cases.filter(c=>c[2]).map(([name,,range])=>({path:name,...range}));
  const reply=await call(900,{paths:req,ranges});
  assert(!reply.error && reply.result?.isError===false);
  const body=reply.result.structuredContent;
  assert.deepEqual([body.ok,body.requestedCount,body.returnedCount,body.skipped,body.truncated],[true,5,5,[],true]);
  for (const [i,[name,raw,range,content,lines,truncated]] of cases.entries()) {
    const item=body.items[i];
    assert.deepEqual([item.path,item.content,item.returnedBytes,item.bytes,item.lineCount,item.truncated,item.sha256],
      [name,content,Buffer.byteLength(content),raw.length,lines,truncated,createHash('sha256').update(raw).digest('hex')]);
    assert.deepEqual(item.lineRange, range ? {...range,endLine:lines < range.startLine ? range.startLine-1 : range.endLine,totalLines:lines} : undefined);
  }
  const streamed=await call(901,{paths:['window-stream.txt'],startLine:2,endLine:2,guidanceMode:'compact'});
  const item=streamed.result?.structuredContent?.items?.[0];
  assert.deepEqual([item?.content,item?.sha256,item?.lineRange],['final�\n',createHash('sha256').update(large).digest('hex'),
    {startLine:2,endLine:2,totalLines:3}]);
  assert.equal(item.writeHint,undefined,'streamed compact advice still observes selected text');
  // The full advisory uses the whole decoded file even when only one short
  // line is returned, and is exercised through the public tool call.
  const full=await call(902,{paths:['window-stream.txt'],startLine:2,endLine:2,guidanceMode:'full'});
  const fullItem=full.result?.structuredContent?.items?.[0];
  assert.equal(full.result?.isError,false);
  assert.equal(fullItem?.content,'final�\n');
  assert.deepEqual(fullItem?.writeGuidance?.fileShape,
    {bytes:large.length,lineCount:3,extension:'.txt',interpolationMarkers:0});
  assert.deepEqual(fullItem?.writeGuidance?.reasons,['file is '+large.length+' bytes']);
  assert.equal(fullItem?.writeGuidance?.recommendedMode,'exact-replace');
  const privateMarker='PORTABLE_READ_MUST_NOT_DISCLOSE_THIS_FIXTURE';
  fs.writeFileSync(path.join(project,'.env'),privateMarker,{flag:'wx',mode:0o600});
  try {
    const denied=await call(903,{paths:['.env'],guidanceMode:'full'});
    assert(denied.result?.isError===true || denied.error);
    assert(!JSON.stringify(denied).includes(privateMarker));
    assert(!denied.result?.structuredContent?.items?.length);
  } finally { fs.unlinkSync(path.join(project,'.env')); }
  return {mixedFiveFileRead:true,splitUtf8:true,rawDigest:true,streamedInclusiveWindow:true,
    wholeFileAdvisoryOnWindow:true,sensitiveAdmissionPreserved:true};
}
