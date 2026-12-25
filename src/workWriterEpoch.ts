// Fresh-generation membership in the existing Work writer epoch. Membership
// is a durable debt, not a clean receipt. Neither PID death nor acquisition
// of the separate OS fence is evidence that an enrolled producer flushed.
import { createHash, randomUUID } from 'node:crypto';
import { isMainThread, parentPort } from 'node:worker_threads';
import * as fs from 'node:fs';
import * as path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { retainWorkWriterLifetime } from './workWriterLifetime.ts';

// Load the same immutable schema data that the Rust fixture includes at
// compile time. Only this declaration is shared; membership and publication
// still require the existing owner and live database checks below.
const schemaBytes = fs.readFileSync(new URL('../crates/relai-work/schema/workWriterEpochSchema.json', import.meta.url));
if (createHash('sha256').update(schemaBytes).digest('hex')
  !== '3506c0d51b0f0c445d39f896171295470637746d43f84635a3359cb15d42b444') {
  throw new Error('The bundled v2 Work writer schema changed.');
}
const {
  epochKey: WIRE_EPOCH,
  memberPrefix: PREFIX,
  memberFunction: ACTOR,
  refusalCode: DENIED,
  triggers: rules
} = JSON.parse(schemaBytes.toString('utf8')) as Readonly<{
  epochKey: string;
  memberPrefix: string;
  memberFunction: string;
  refusalCode: string;
  triggers: readonly Readonly<{name: string; ddl: string}>[];
}>;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;
type Lifetime = NonNullable<ReturnType<typeof retainWorkWriterLifetime>>;
type Entry = { phase: 'joining'|'active'|'retiring'|'retired'; readonly id: string; readonly epoch: string; readonly life: Lifetime; retirementUncertain?:boolean };
const participants = new Map<string,Entry>();
const refuse = (): never => { throw Object.assign(new Error('This Work writer cohort requires explicit recovery.'), {code:DENIED}); };
function identity(file:string):string {
  const info=fs.lstatSync(file,{bigint:true});
  if(!info.isFile() || info.nlink!==1n || info.uid!==BigInt(process.geteuid!()) || (info.mode&0o022n)!==0n) refuse();
  return String(info.dev)+':'+String(info.ino);
}
export function isWorkWriterV2(value:unknown):value is `2:${string}` { return typeof value==='string' && value.startsWith('2:'); }
export function inspectWorkWriterV2(db:DatabaseSync,epoch:unknown,file?:string):string {
  if(!isWorkWriterV2(epoch))return refuse();
  const parts=epoch.split(':');
  if(parts.length!==4 || !UUID.test(parts[1]??'') || !/^\d+$/u.test(parts[2]??'') || !/^\d+$/u.test(parts[3]??''))return refuse();
  if(file && parts.slice(2).join(':')!==identity(file))return refuse();
  const lookup=db.prepare("SELECT sql FROM sqlite_schema WHERE type='trigger' AND name=?");
  for(const r of rules) if(lookup.get(r.name)?.sql!==r.ddl)return refuse();
  return epoch;
}

// Only the unpublished database of an atomically created profile enters here.
// It is not an update/adoption API for any active or recovered Work database.
export function initializeUnpublishedWorkWriterV2(db:DatabaseSync,file:string):string {
  if(!db.isTransaction || db.prepare('SELECT 1 FROM state_meta WHERE key=? OR key GLOB ?').get(WIRE_EPOCH,PREFIX+'*')
    || db.prepare('SELECT 1 FROM task_history LIMIT 1').get())return refuse();
  const epoch='2:'+randomUUID()+':'+identity(file);
  db.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)').run(WIRE_EPOCH,epoch);
  for(const r of rules)db.exec(r.ddl);
  return inspectWorkWriterV2(db,epoch,file);
}

function currentMember(member:Entry):boolean {
  try{return member.life.current() && member.epoch.split(':').slice(2).join(':')===identity(member.life.databaseFile);}
  catch{return false;}
}

export function selectedWorkWriter(directory:string):Entry|undefined {
  const member=participants.get(path.resolve(directory));
  if(member && (!currentMember(member) || member.phase!=='active'))return refuse();
  return member;
}
export function registerWorkMemberFunction(db:DatabaseSync,member:Entry|undefined):void {
  db.function(ACTOR, {deterministic:false}, (phase:unknown) =>
    member && currentMember(member) && member.phase===phase ? member.id : null);
}

export function assertWorkWriterMembership(db:DatabaseSync,member:Entry|undefined):void {
  const e=db.prepare('SELECT value FROM state_meta WHERE key=?').get(WIRE_EPOCH)?.value;
  if(!isWorkWriterV2(e)){ if(member)return refuse(); return; }
  if(!member || member.phase!=='active' || !currentMember(member) || e!==member.epoch)return refuse();
  inspectWorkWriterV2(db,e,member.life.databaseFile);
  if(!db.prepare('SELECT 1 FROM state_meta WHERE key=? AND value=?').get(PREFIX+member.id,e))return refuse();
}

// Callback returns a new *existing* SQLite handle, already rooted in life.
// This function has no request-derived trigger, and never initializes a DB.
export function joinWorkWriterMembership(directory:string,life:Lifetime,open:()=>DatabaseSync,requiredEpoch?:unknown):void {
  const key=path.resolve(directory);
  if(participants.has(key) || !life.current())return refuse();
  const db=open();
  try {
    db.exec('BEGIN IMMEDIATE');
    const e=db.prepare('SELECT value FROM state_meta WHERE key=?').get(WIRE_EPOCH)?.value;
    const epoch=inspectWorkWriterV2(db,e,life.databaseFile);
    if(requiredEpoch!==undefined && epoch!==requiredEpoch)return refuse();
    const member:Entry={life,epoch,id:randomUUID(),phase:'joining'};
    registerWorkMemberFunction(db,member);
    db.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)').run(PREFIX+member.id,epoch);
    if(!life.current())return refuse();
    db.exec('COMMIT');member.phase='active';participants.set(key,member);
  }finally{if(db.isTransaction)db.exec('ROLLBACK');db.close();}
}

// Private lifecycle join is the *only* intended caller. Its release barrier
// closes admissions beforehand; never clear a member by name, age, or PID.
export function finishWorkWriterMembership(directory:string,open:()=>DatabaseSync):void {
  const key=path.resolve(directory),member=selectedWorkWriter(key);
  if(!member || member.retirementUncertain)return refuse();
  let db:DatabaseSync|undefined;
  try{
    db=open();
    db.exec('BEGIN IMMEDIATE');assertWorkWriterMembership(db,member);
    member.phase='retiring';registerWorkMemberFunction(db,member);
    if(db.prepare('DELETE FROM state_meta WHERE key=? AND value=?').run(PREFIX+member.id,member.epoch).changes!==1
      || !member.life.current())return refuse();
    db.exec('COMMIT');
  }finally{
    // A failed acknowledgement permanently stops this local producer. Any
    // unresolved durable member is preserved for explicit reconciliation.
    member.phase='retired';if(db?.isTransaction)db.exec('ROLLBACK');db?.close();
  }
}

// Only the existing private worker channel may borrow its parent producer's
// membership. It cannot enroll or retire one; SQL rechecks the durable row.
export function workWriterWorkerTicket(directory:string):{id:string;epoch:string}|undefined {
  const m=selectedWorkWriter(directory);
  return m ? {id:m.id,epoch:m.epoch} : undefined;
}
export function withWorkWriterWorkerTicket<T>(directory:string,ticket:unknown,operation:()=>T):T {
  if(!ticket)return operation();
  if(isMainThread || !parentPort || typeof ticket!=='object')return refuse();
  const t=ticket as Record<string,unknown>,key=path.resolve(directory);
  if(typeof t.id!=='string' || !UUID.test(t.id) || !isWorkWriterV2(t.epoch) || participants.has(key))return refuse();
  const life=retainWorkWriterLifetime(key,true);
  if(!life)return refuse();
  const member:Entry={phase:'active',id:t.id,epoch:t.epoch,life};participants.set(key,member);
  try{return operation();} finally{member.phase='retired';participants.delete(key);}
}

// Stop this local generation without changing any durable row. This also
// prevents a surviving callback from writing after a failed transport drain.
export function leaveWorkWriterUnretired(directory:string):void {
  const member=participants.get(path.resolve(directory));
  if(member)member.phase='retired';
}
export function recordUnconfirmedWorkPrune(directory:string):void {
  const member=participants.get(path.resolve(directory));
  if(member)member.retirementUncertain=true;
}
