// Test-only actual native spawn witness, never a production owner or
// a source of admission. No read or write to command/control streams.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import childProcess from 'node:child_process';
import path from 'node:path';
import {syncBuiltinESMExports} from 'node:module';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {isMainThread} from 'node:worker_threads';
import {createHash} from 'node:crypto';

const MAX_OWNER_BYTES=128*1024*1024;
const LABELS=new Set(['public','private-exec-stdio','unexpected-native','git-observation']);
const sameStat=(a,b)=>a.dev===b.dev && a.ino===b.ino && a.size===b.size
  && a.mode===b.mode && a.ctimeNs===b.ctimeNs;
const close=fd=>{if(fd!==null)try{fs.closeSync(fd);}catch{}};

function boundedHash(fd, stat) {
  if (!stat.isFile() || stat.size<=0n || stat.size>BigInt(MAX_OWNER_BYTES)) return null;
  const size=Number(stat.size), buffer=Buffer.alloc(Math.min(size,65536)), hash=createHash('sha256');
  for(let offset=0;offset<size;) {
    const bytes=fs.readSync(fd,buffer,0,Math.min(buffer.length,size-offset),offset);
    if(!bytes) return null;
    hash.update(buffer.subarray(0,bytes));
    offset+=bytes;
  }
  if(fs.readSync(fd,buffer,0,1,size)!==0 || !sameStat(stat,fs.fstatSync(fd,{bigint:true}))) return null;
  return hash.digest('hex');
}

export function nativeLaunchLabel(file,argv,role,pid=process.pid) {
  const descriptor=typeof file==='string' && file.startsWith('/proc/'+pid+'/fd/')
    && /^[0-9]+$/u.test(file.slice(file.lastIndexOf('/')+1));
  const action=Array.isArray(argv) && argv[0]==='--installed-mcp-action';
  if(!descriptor && !action) return null;
  if(!descriptor || !action || !['stdio','authenticated-http'].includes(role) || argv[1]!==role) return 'unexpected-native';
  if(argv.length===2) return 'public';
  if(argv.length===3 && argv[2]==='--exec-stdio') return 'private-exec-stdio';
  return 'unexpected-native';
}

// expectedSha256 comes from the test's separately verified package, not the
// launch, the child, or a production dispatch record.
export function makeLiveSpawnObserver({spawn,canonicalPath,expectedSha256,classify,onRecord}) {
  assert(/^[a-f0-9]{64}$/u.test(expectedSha256));
  const pin=fs.lstatSync(canonicalPath,{bigint:true});
  assert(pin.isFile() && (pin.mode&0o111n)!==0n && (pin.mode&0o022n)===0n);
  const asset=fs.openSync(canonicalPath,fs.constants.O_RDONLY|fs.constants.O_NOFOLLOW|fs.constants.O_NONBLOCK);
  try{
    assert(sameStat(pin,fs.fstatSync(asset,{bigint:true})) && boundedHash(asset,pin)===expectedSha256,
      'cold test artifact identity does not match the verified release archive');
  }finally{close(asset);}
  let ordinal=0;

  function openMatching(path) {
    let fd=null;
    try {
      fd=fs.openSync(path,fs.constants.O_RDONLY|fs.constants.O_NONBLOCK);
      const stat=fs.fstatSync(fd,{bigint:true});
      if(!sameStat(pin,stat) || boundedHash(fd,stat)!==expectedSha256) {
        close(fd);
        return null;
      }
      return fd;
    }catch{
      close(fd);
      return null;
    }
  }

  return function spawnWithWitness(file,argv) {
    const label=classify(file,argv);
    if(label===null) return Reflect.apply(spawn,this,arguments);
    const sequence=++ordinal;
    const recordLabel=LABELS.has(label)?label:'unexpected-native';
    // Publish intent synchronously before spawning. A pending launch cannot
    // disappear from a zero-owner denial just because it has not emitted spawn.
    onRecord(Object.freeze({stage:'intent',label:recordLabel,sequence}));
    const usable=LABELS.has(label)&&label!=='unexpected-native'&&typeof file==='string'
      && file.startsWith('/proc/'+process.pid+'/fd/') && /^[0-9]+$/u.test(file.slice(file.lastIndexOf('/')+1));
    const launchFd=usable?openMatching(file):null;
    let settled=false;
    const finish=hashMatch=>{
      if(settled) return;
      settled=true;
      close(launchFd);
      onRecord(Object.freeze({stage:'terminal',label:recordLabel,sequence,hashMatch}));
    };
    let child;
    try {
      child=Reflect.apply(spawn,this,arguments);
    } catch(error) {
      finish(false);
      throw error;
    }
    child.once('spawn',()=>{
      // On successful spawn the kernel has completed exec. The real current
      // installed child is still waiting for the parent's Ready/Go turn;
      // verify the child executable while the original pre-pin is still held.
      if(launchFd===null || !Number.isSafeInteger(child.pid) || child.pid<=0
        || child.exitCode!==null || child.signalCode!==null) {
        finish(false);
        return;
      }
      const actual=openMatching('/proc/'+child.pid+'/exe');
      if(actual===null) { finish(false); return; }
      let verified=false;
      try { verified=sameStat(fs.fstatSync(launchFd,{bigint:true}),fs.fstatSync(actual,{bigint:true})); }
      catch {}
      finally { close(actual); }
      finish(verified);
    });
    // Async spawn failures never emit 'spawn'; do not attach an error handler
    // that could mask existing unhandled-error semantics in the real host.
    child.once('close',()=>finish(false));
    return child;
  };
}

export function assertExactNativeLaunchSlice(records,start,expectedLabels,{allowGit=true}={}) {
  const observed=records.slice(start).sort((a,b)=>a.sequence-b.sequence);
  for (const [i, row] of observed.entries()) {
    assert.equal(row.sequence,start+i+1,'missing or duplicate spawn witness sequence');
    if (row.label==='git-observation') assert.equal(row.hashMatch,false);
  }
  const owners = allowGit ? observed.filter(row => row.label !== 'git-observation') : observed;
  assert.equal(owners.length,expectedLabels.length,'unexpected number of genuine native launch observations');
  for (const [i, expected] of expectedLabels.entries()) {
    assert.equal(owners[i].label,expected,'wrong native argv or unexpected program');
    assert.equal(owners[i].hashMatch,true,'unverified launched canonical executable');
  }
}


const SETTINGS = 'RELAI_TEST_PUSH_LIVE_WITNESS';
const MAX_RECORDS = 4096;
const MAX_JOURNAL = 1024 * 1024;

function fixtureNodeOptions() {
  const preload=pathToFileURL(fs.realpathSync(fileURLToPath(import.meta.url))).href;
  // An internal, canonical file URL; permit no whitespace, quotes, or
  // escaping that NODE_OPTIONS could parse as another option.
  assert(/^file:\/\/\/[A-Za-z0-9._/%-]+$/u.test(preload),'invalid installed witness preload path');
  return '--import='+preload;
}

export function completeLaunchWitnessRecords(events) {
  const launches=[];
  assert(events.length<=2*MAX_RECORDS,'installed launch witness overflowed');
  for(const row of events) {
    assert(row && LABELS.has(row.label) && Number.isSafeInteger(row.sequence)
      && row.sequence>0 && row.sequence<=MAX_RECORDS,'invalid installed launch witness row');
    if(row.stage==='intent') {
      assert.equal(Object.keys(row).length,3,'invalid installed launch intent');
      assert.equal(row.sequence,launches.length+1,'missing or duplicate spawn witness intent');
      launches.push({label:row.label,sequence:row.sequence,hashMatch:null});
    } else {
      assert(row.stage==='terminal' && typeof row.hashMatch==='boolean' && Object.keys(row).length===4,
        'invalid installed launch terminal');
      const intent=launches[row.sequence-1];
      assert(intent && intent.label===row.label && intent.hashMatch===null,
        'missing, mismatched or duplicate spawn witness terminal');
      intent.hashMatch=row.hashMatch;
    }
  }
  assert(launches.every(row=>row.hashMatch!==null),'installed launch witness has a pending intent');
  return launches;
}

// Called only with detectInstalledStage2Artifact's archive-verified pin;
// compare the live descriptor/child inode to the installed binary, not tar.
export function makeInstalledPushLaunchWitness(directory, artifact, role, entry) {
  assert(['stdio','authenticated-http'].includes(role));
  assert(path.isAbsolute(artifact?.binaryPath ?? '') && /^[a-f0-9]{64}$/u.test(artifact?.serviceSha256 ?? ''));
  const journal = path.join(fs.mkdtempSync(path.join(directory,'push-launch-witness-')),'launches.jsonl');
  const settings = {journal,role,entry:fs.realpathSync(entry),
    canonicalPath:artifact.binaryPath,expectedSha256:artifact.serviceSha256};
  return {
    env:{NODE_OPTIONS:fixtureNodeOptions(),[SETTINGS]:JSON.stringify(settings)},
    bind(pid) {
      return () => {
        assert(Number.isSafeInteger(pid) && pid > 0, 'normal installed launcher has no process identity');
        const stat=fs.lstatSync(journal, {throwIfNoEntry:false});
        assert(stat?.isFile() && stat.size > 0 && stat.size < MAX_JOURNAL,
          'missing or invalid installed launch witness');
        const lines=fs.readFileSync(journal,'utf8').split('\n');
        assert.equal(lines.pop(),'','incomplete installed launch witness');
        assert.deepEqual(JSON.parse(lines.shift()),{pid,role},'launch witness belongs to another process or role');
        return completeLaunchWitnessRecords(lines.map(line=>JSON.parse(line)));
      };
    }
  };
}

// Preload on the opt-in fixture launcher only, never a Compose worker or a
// forked script. The journal is separate from application stdout/stderr and
// command FD 3, and contains no protocol frames, env, or arguments.
if (isMainThread && process.env[SETTINGS]) {
  const config=JSON.parse(process.env[SETTINGS]);
  if (process.argv[1] && fs.realpathSync(process.argv[1])===config.entry) {
    assert.equal(process.env.NODE_OPTIONS,fixtureNodeOptions(),'unexpected fixture Node options');
    delete process.env[SETTINGS];
    delete process.env.NODE_OPTIONS;
    const journal=fs.openSync(config.journal,'wx',0o600);
    const record=value=>{
      const line=Buffer.from(JSON.stringify(value)+'\n');
      assert.equal(fs.writeSync(journal,line),line.length,'incomplete installed launch witness write');
    };
    record({pid:process.pid,role:config.role});
    childProcess.spawn=makeLiveSpawnObserver({
      spawn:childProcess.spawn,
      canonicalPath:config.canonicalPath,expectedSha256:config.expectedSha256,
      classify:(file,argv)=>nativeLaunchLabel(file,argv,config.role)
        ?? (['git','/usr/bin/git','/bin/git'].includes(file)?'git-observation':'unexpected-native'),
      onRecord:row=>{
        // Keep one synchronous overflow sentinel rather than silently dropping
        // a launch when the bounded journal has reached its limit.
        if(row.sequence<=MAX_RECORDS || (row.stage==='intent' && row.sequence===MAX_RECORDS+1)) record(row);
      }
    });
    syncBuiltinESMExports();
  }
}
