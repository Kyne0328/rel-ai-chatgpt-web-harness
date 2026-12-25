// Existing projection/worker suite uses only fresh test-created state folders.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { fork, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { initializeStateDatabase, joinExistingWorkWriterCohort, maintainStateDatabase, openStateDatabase, publishFreshWorkWriterCohort } from '../../src/stateDatabase.ts';
import { prepareInstalledWorkReadState } from '../../src/installedWorkReadStartup.ts';
import { registerWorkWriterConnection } from '../../src/workReadHandoffStorage.ts';
import { hasWorkWriterLifetimeSlot } from '../../src/workWriterLifetime.ts';

const writerSchema = JSON.parse(fs.readFileSync(new URL('../../crates/relai-work/schema/workWriterEpochSchema.json', import.meta.url), 'utf8'));

function assertPublishedWriterSchema(dir) {
  const db = new DatabaseSync(path.join(dir, 'durable-state.sqlite'), {readOnly:true});
  try {
    const triggers = db.prepare(`SELECT name, sql AS ddl FROM main.sqlite_schema
      WHERE type='trigger' AND name GLOB 'work_writer_epoch_*_v2' ORDER BY rowid`)
      .all().map(({name,ddl})=>({name,ddl}));
    assert.equal(triggers.length,21);
    assert.deepEqual(triggers,writerSchema.triggers);
    const parts = ['epochKey','memberPrefix','memberFunction','refusalCode'].map(key=>writerSchema[key])
      .concat(triggers.flatMap(({name,ddl})=>[name,ddl]),'');
    // Pin the original on-disk v2 schema, including its creation order.
    assert.equal(createHash('sha256').update(parts.join('\0')).digest('hex'),
      '5b7d3f7a86ee959baba52aa86a78ccf4936b1d412af765b8417e5519fec77b8b');
  } finally { db.close(); }
}

const slot = 'work-writer-lifetime-v1.sqlite';
const file = fileURLToPath(import.meta.url);
if (process.argv[1] === file && process.argv[2] === '--publish') {
  publishFreshWorkWriterCohort({stateDir:process.argv[3]});
}
if (process.argv[1] === file && process.argv[2] === '--producer') {
  const stateDir = process.argv[3];
  try {
    joinExistingWorkWriterCohort({stateDir});
    const db = openStateDatabase({stateDir});
    const before = fs.statSync(path.join(stateDir,slot),{bigint:true});
    db.close(); // Closing the actual Work handle must not release the cohort.
    process.on('message', async command => {
      if (command === 'exit') process.exit(0);
      if (command === 'flush') {
        const {recordTaskActivityEvent,flushTaskHistoryPersistence} = await import('../../src/taskHistoryStore.ts');
        const id = 'lifetime-fixture', now = new Date().toISOString();
        recordTaskActivityEvent({stateDir}, {task:{id,taskId:id,sessionId:id,workspace:'app',status:'planning',title:id,startedAt:now},
          activityEvent:{eventId:id,timestamp:now,summary:id}}, {defer:true});
        const result = await flushTaskHistoryPersistence();
        process.send({ok:result.ok,pending:result.pending});
      }
    });
    process.send({held:[String(before.dev),String(before.ino)]});
  } catch (error) {
    process.send({error:error.code}, () => process.exit(0));
  }
}

export async function checkWorkWriterLifetime(root) {
  if (process.platform !== 'linux') return;
  const children = new Set();
  const start = async stateDir => {
    const child = fork(file,['--producer', stateDir], {execArgv:[],timeout:30_000,
      env:{...process.env, HOME:root, REL_AI_MCP_STATE_DIR:stateDir}, stdio:['ignore','ignore','inherit','ipc']});
    children.add(child);
    const exited=once(child,'exit').then(result=>{children.delete(child);return result;});
    const reply=await Promise.race([once(child,'message').then(([message])=>message),
      exited.then(()=>{throw new Error('Work lifetime fixture exited before reporting admission');})]);
    return {child,exited,reply};
  };
  const stop=async holder=>{ holder.child.send('exit');assert.deepEqual(await holder.exited,[0,null]); };
  const exclusive=dir=>{ // Independent connection; EMPTY rollback database, never the WAL Work database.
    const conn=new DatabaseSync(path.join(dir,slot),{timeout:0});
    try {assert.equal(conn.prepare('PRAGMA main.journal_mode=MEMORY').get().journal_mode,'memory');conn.exec('BEGIN EXCLUSIVE');return conn;} catch(e) {conn.close();throw e;}
  };
  const busy=dir=>assert.throws(()=>exclusive(dir),err=>(err.errcode & 255)===5);
  const make=name=>{const dir=path.join(root,name);fs.mkdirSync(dir,{mode:0o700});return dir;};
  const publish=name=>{
    const dir=path.join(root,name);
    const result=spawnSync(process.execPath,[file,'--publish',dir],{stdio:['ignore','pipe','pipe'],env:{...process.env,HOME:root}});
    assert.equal(result.status,0,result.stderr.toString());
    assertPublishedWriterSchema(dir);
    return dir;
  };
  const readMembers=dir=>{
    const db=new DatabaseSync(path.join(dir,'durable-state.sqlite'),{readOnly:true});
    try{return db.prepare("SELECT key,value FROM state_meta WHERE key GLOB 'work_writer_member_v2:*' ORDER BY key").all();}
    finally{db.close();}
  };
  try {
    const fresh=make('unopened');assert.equal(openStateDatabase({stateDir:fresh},{readonly:true}),null);
    assert.deepEqual(fs.readdirSync(fresh),[],'read-only omission must not establish a cohort');
    for (const reverse of [false,true]) {
      const dir=publish(reverse?'reverse':'forward');
      const a=await start(dir), b=await start(dir);
      assert(a.reply.held); assert.deepEqual(a.reply,b.reply,'two real writers must hold exactly one inode');
      busy(dir);
      const flushed=once(a.child,'message'); a.child.send('flush');
      assert.deepEqual((await flushed)[0],{ok:true,pending:0}); busy(dir);
      // A normal user of durable-state can still take its own transaction.
      const data=new DatabaseSync(path.join(dir,'durable-state.sqlite'));
      try {data.exec('BEGIN IMMEDIATE; ROLLBACK');} finally {data.close();}
      const [first,second]=reverse?[b,a]:[a,b]; await stop(first); busy(dir); await stop(second);
      const ex=exclusive(dir);
      try {const blocked=await start(dir);assert.deepEqual(blocked.reply,{error:'WORK_WRITER_COHORT_BUSY'});await blocked.exited;}
      finally {ex.close();}
      const after=await start(dir);assert.deepEqual(after.reply,a.reply);await stop(after);
      assert.equal(fs.statSync(path.join(dir,slot)).size,0);
    }
    const crash=publish('abrupt'), producer=await start(crash); assert(producer.reply.held);busy(crash);
    const live=readMembers(crash);assert.equal(live.length,1);assert.match(live[0].value,/^2:/);
    producer.child.kill('SIGKILL');assert.deepEqual(await producer.exited,[null,'SIGKILL']);
    const ex=exclusive(crash);ex.close();
    // Death releases only the kernel lock. The same durable producer debt
    // survives even when there is no process with a lock any more.
    assert.deepEqual(readMembers(crash),live);
    const stored=new DatabaseSync(path.join(crash,'durable-state.sqlite'));
    try {
      // The genuine older opener registers only the v1 epoch function.
      registerWorkWriterConnection(stored);
      assert.equal(stored.prepare('SELECT relai_work_writer_epoch_v1() AS epoch').get().epoch,1);
      assert.throws(()=>stored.prepare("UPDATE state_meta SET value='9' WHERE key='task_history_clear_revision_v1'").run(),
        /relai_work_writer_member_v2|WORK_WRITER_COHORT_UNAVAILABLE/);
      assert.equal(stored.prepare("SELECT value FROM state_meta WHERE key='task_history_clear_revision_v1'").get().value,'0');
    } finally {stored.close();}
    const bad=make('unsupported');fs.writeFileSync(path.join(bad,slot),'not an empty coordination file');
    const refused=await start(bad);assert.deepEqual(refused.reply,{error:'WORK_WRITER_COHORT_UNAVAILABLE'});await refused.exited;
    assert.equal(fs.existsSync(path.join(bad,'durable-state.sqlite')),false);
    const linked=publish('linked-state'), logical=path.join(root,'state-alias');
    fs.symlinkSync(path.basename(linked),logical);
    const viaAlias=await start(logical), viaTarget=await start(linked);
    assert(viaAlias.reply.held); assert.deepEqual(viaAlias.reply,viaTarget.reply,'the existing configured directory alias and physical path must share one fence');
    await stop(viaTarget);busy(linked);await stop(viaAlias);
    // This is the ordinary installed startup callback, not a separate profile
    // acceptance rule. Keep logical paths in both public persistence results.
    const config={stateDir:logical};joinExistingWorkWriterCohort(config);
    const started=initializeStateDatabase(config,undefined,prepareInstalledWorkReadState);
    assert.equal(started.ok,true);assert.equal(started.path,path.join(logical,'durable-state.sqlite'));
    const maintained=maintainStateDatabase(config);
    assert.equal(maintained.ok,true);assert.equal(maintained.backupPath,path.join(logical,'durable-state.sqlite.bak'));
    const aliasDb=openStateDatabase(config);
    try {
      const destination=make('new-target');fs.renameSync(logical,path.join(root,'old-alias'));fs.symlinkSync(path.basename(destination),logical);
      assert.throws(()=>openStateDatabase({stateDir:logical}),{code:'WORK_WRITER_COHORT_UNAVAILABLE'});
      assert.deepEqual(fs.readdirSync(destination),[],'changing the state alias must not initialize a second gate or Work database');
    } finally {aliasDb.close();}
    const moved=publish('replaced'), selected={stateDir:moved};
    joinExistingWorkWriterCohort(selected);
    const db=openStateDatabase(selected);
    try {
      const stmt=db.prepare("UPDATE state_meta SET value='1' WHERE key='task_history_clear_revision_v1'");
      fs.renameSync(path.join(moved,slot),path.join(moved,'old-fence'));fs.writeFileSync(path.join(moved,slot),'',{mode:0o600});
      assert.throws(()=>stmt.run(),/WORK_WRITER_COHORT_UNAVAILABLE/);
      assert.throws(()=>openStateDatabase(selected),{code:'WORK_WRITER_COHORT_UNAVAILABLE'});
    } finally {db.close();}
    // The existing installed callback still accepts ordinary configurations
    // that pre-date the opt-in and creates neither slot nor membership.
    const shared=make('legacy-group-writable'), parent=make('legacy-alias-parent');
    fs.chmodSync(shared,0o770);fs.chmodSync(parent,0o770);
    const legacyLink=path.join(parent,'accepted-state');fs.symlinkSync(shared,legacyLink);
    for(const stateDir of [shared,legacyLink]){
      assert.equal(initializeStateDatabase({stateDir},undefined,prepareInstalledWorkReadState).ok,true);
      assert.equal(hasWorkWriterLifetimeSlot(stateDir),false);
      assert.throws(()=>publishFreshWorkWriterCohort({stateDir}));
      assert.throws(()=>joinExistingWorkWriterCohort({stateDir}),{code:'WORK_WRITER_COHORT_UNAVAILABLE'});
      assert.equal(hasWorkWriterLifetimeSlot(stateDir),false);
    }
    // Restore a real SQLite backup into a different physical file; the
    // recorded generation cannot be used to join this named replacement.
    const restored=publish('restored'), member=await start(restored);await stop(member);
    const backup=path.join(restored,'copy.sqlite'), original=path.join(restored,'durable-state.sqlite');
    const archive=new DatabaseSync(original);
    try{archive.exec("VACUUM INTO '"+backup.replaceAll("'","''")+"'");} finally{archive.close();}
    fs.renameSync(backup,original);
    assert.equal(readMembers(restored).length,1);
    const rejected=await start(restored);assert.deepEqual(rejected.reply,{error:'WORK_WRITER_COHORT_UNAVAILABLE'});await rejected.exited;
    assert.throws(()=>initializeStateDatabase({stateDir:restored},undefined,prepareInstalledWorkReadState),
      {code:'WORK_WRITER_COHORT_UNAVAILABLE'});
    assert.equal(readMembers(restored).length,1);

  } finally {await Promise.all([...children].map(async child=>{const exit=once(child,'exit');child.kill();await exit;}));}
}
