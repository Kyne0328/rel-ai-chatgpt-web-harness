// Exercise the public Work history route after a real npm install, not the Wasm ABI in isolation.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

const workspace = 'history-fixture';
const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
const sha = bytes => createHash('sha256').update(bytes).digest('hex');

async function checkHistory(rpc, foreignStatus, withoutWasm) {
  let serial = 300;
  const call = (send, args) => send(++serial,'tools/call',{ name:'relai_work', arguments:{ workspace,...args } });
  const good = async (send, args) => {
    const reply = await call(send,args);
    assert.equal(reply.result?.isError, false, JSON.stringify(reply.result?.structuredContent?.error));
    const body = reply.result.structuredContent;
    assert.equal(body.ok, true); return body;
  };
  const begin = (send, title) => good(send,{ action:'begin',mode:'normal',bootstrap:'none',
    title,objective:'Compare the fixture receipts.',steps:[{id:'check',title:'Check fixture',status:'pending'}] });
  const args = { action:'history',kind:'tasks',limit:100,maxResponseBytes:65536 };
  const titles = new Map();
  for (let i = 0; i < 4; i++) {
    const title = 'History fixture ' + i + ': Ñ雪';
    const b = await begin(rpc,title);
    assert.match(b.work_id,uuid); titles.set(b.work_id,title);
  }
  assert.equal(titles.size,4);
  // Begin returns only after its final lifecycle receipt is committed. The
  // history projection preserves work.begin across the tracker/audit merge;
  // require all four final issuer receipts immediately before pagination.
  const settled = await good(rpc,{...args,kind:'activity'});
  const ready = new Set(settled.entries.filter(e => titles.has(e.work_id)
    && e.workspace === workspace && e.tool === 'work.begin' && e.status === 'succeeded'
    && e.summary === 'Started logical task “'+titles.get(e.work_id)+'”.').map(e => e.work_id));
  assert.equal(ready.size,titles.size,`Only ${ready.size}/${titles.size} final Begin receipts reached history`);
  const full = await good(rpc,args);
  assert.equal(full.kind,'tasks'); assert.equal(full.workspace,workspace); assert.equal(full.hasMore,false);
  assert.deepEqual(new Set(full.tasks.map(row => row.work_id)),new Set(titles.keys()));
  for (const row of full.tasks) {
    assert.match(row.startedAt,/^\d+$/);
    assert(Number.isFinite(Date.parse(row.updatedAt))); assert.match(row.cursor,/^[A-Za-z0-9_-]+$/);
    assert.deepEqual(row,{work_id:row.work_id,workspace,title:titles.get(row.work_id),status:'planning',
      updatedAt:row.updatedAt,startedAt:row.startedAt,endedAt:'',cursor:row.cursor});
  }
  const got = new Set();
  let cursor = '', pages = 0;
  do {
    const page = await good(rpc,{...args,maxResponseBytes:2048,...(cursor ? {cursor} : {})});
    assert(Buffer.byteLength(JSON.stringify(page)) <= 2048, 'history exceeded its public response budget');
    // The stock outer 2 KiB envelope can advertise more on its final compact
    // row. In that case the next cursor legitimately yields an empty last page.
    assert(++pages <= titles.size + 1);
    if (!page.tasks.length) {
      assert.equal(page.hasMore,false); assert.equal(page.cursor,''); assert.equal(got.size,titles.size);
    }
    for (const row of page.tasks) {
      assert.equal(row.workspace,workspace); assert(titles.has(row.work_id)); assert(!got.has(row.work_id));
      got.add(row.work_id);
    }
    if (page.hasMore) assert.equal(page.cursor,page.tasks.at(-1).cursor);
    cursor = page.hasMore ? page.cursor : '';
  } while (cursor);
  assert(pages > 1); assert.deepEqual(got,new Set(titles.keys()));
  const [id,title] = titles.entries().next().value;
  const activity = await good(rpc,{...args,kind:'activity',taskId:id});
  assert.equal(activity.entries.length,1);
  const e = activity.entries[0];
  assert.match(e.eventId,uuid); assert(Number.isFinite(Date.parse(e.timestamp))); assert.match(e.cursor,/^[A-Za-z0-9_-]+$/);
  assert.deepEqual(e,{eventId:e.eventId,operationId:e.eventId,work_id:id,workspace,timestamp:e.timestamp,tool:'work.begin',
    status:'succeeded',summary:'Started logical task “'+title+'”.',errorCode:'',cursor:e.cursor});
  const scoped = {...args,cursor:full.tasks[0].cursor};
  const denied = async (send, arg) => {
    const reply = await call(send,arg);
    assert.equal(reply.result?.isError,true);
    const body=reply.result.structuredContent;
    assert.equal(body.errorCode,'INVALID_HISTORY_REQUEST');
    assert(!body.tasks && !body.entries);
    assert(!JSON.stringify(body).includes(title));
  };
  await denied(rpc,{...scoped,workspace:'process-other'});
  const verifyPeer = async send => {
    assert((await send(1,'server/discover')).result?.capabilities?.tools);
    await denied(send,scoped);
    if (withoutWasm) {
      const issued = await begin(send,'Missing projection fixture');
      assert.match(issued.work_id,uuid);
      const rejected = await call(send,args); // Nonempty authorized page; JS must not substitute a result.
      assert.equal(rejected.result?.isError,true);
      assert.equal(rejected.result.structuredContent.error,'Work history projection is unavailable.');
      assert(!rejected.result.structuredContent.tasks);
    }
  };
  if (withoutWasm) await withoutWasm(() => foreignStatus(verifyPeer));
  else await foreignStatus(verifyPeer);
  return { taskRows:got.size, boundedPages:pages, activityRows:activity.entries.length,
    workspaceCursorDenied:true,principalCursorDenied:true,missingModuleDenied:Boolean(withoutWasm) };
}

export async function installedWorkHistory({rpc,foreignStatus,packageRoot,archive,selected=false}) {
  const relative = 'bin/relai-native/work-history/project.wasm';
  const wasm = path.join(packageRoot,relative), dir = path.dirname(wasm);
  const bytes = fs.readFileSync(wasm);
  assert(fs.lstatSync(wasm).isFile() && fs.realpathSync(wasm) === wasm && bytes.length > 8 && bytes.length <= 1024*1024);
  const packed = spawnSync('/usr/bin/tar',['-xOzf',archive,'package/'+relative],{
    env:{PATH:'/usr/bin:/bin',LC_ALL:'C'},maxBuffer:1024*1024,timeout:30000});
  assert.equal(packed.status,0,'missing exact packaged Work History module'); assert.deepEqual(bytes,packed.stdout);
  const withoutWasm = async run => {
    // The installed, disposable test prefix is the only thing this control modifies.
    const hold = fs.mkdtempSync(path.join(dir,'.history-acceptance-')), moved = path.join(hold,'module.wasm');
    try {
      fs.renameSync(wasm,moved);
      try { await run(); } finally { fs.renameSync(moved,wasm); }
    } finally { fs.rmdirSync(hold); }
    assert.deepEqual(fs.readFileSync(wasm),bytes);
  };
  // Recovery still ships this shared Wasm, but cannot be the installed
  // History owner. Selected packages assert loss of the canonical executable
  // instead, in the existing last-withdrawal block of the same launcher.
  return {...await checkHistory(rpc,foreignStatus,selected ? null : withoutWasm),wasmSha256:sha(bytes)};
}
