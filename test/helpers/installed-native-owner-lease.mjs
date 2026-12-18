import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const authority = fileURLToPath(new URL('../../scripts/smoke-installed-native-desktop-linux.py',import.meta.url));
const source = String.raw`
import hashlib, os, select, sys
from pathlib import Path
import runpy
hold = runpy.run_path(sys.argv[1])["hold_fixture_probe_lease"]
owner = Path(sys.argv[2])
raw = owner.read_bytes()
if not 0 < len(raw) <= 32*1024*1024 or hashlib.sha256(raw).hexdigest() != sys.argv[3]:
    raise RuntimeError("Unexpected exact fixture executable.")
limit = min(18, int(Path("/proc/sys/fs/lease-break-time").read_text()) - 2)
if limit < 12:
    raise RuntimeError("Fixture owner lease interval is not long enough.")
with hold(owner, raw):
    print("ready", flush=True)
    if not select.select([sys.stdin], [], [], limit)[0] or sys.stdin.readline() != "release\n":
        raise RuntimeError("Fixture owner lease did not receive timely release.")
print("released", flush=True)
`;

export function exactPackageIdentity(file) {
  const s = fs.lstatSync(file,{bigint:true});
  assert(s.isFile() && s.nlink === 1n && s.uid === BigInt(process.geteuid())
    && (s.mode & 0o022n) === 0n && fs.realpathSync(file) === file,'Invalid disposable installed fixture file.');
  return [s.dev,s.ino,s.uid,s.gid,s.mode,s.nlink,s.size,s.mtimeNs,s.ctimeNs];
}

export async function withLeasedCanonicalOwner({canonical,serviceSha256}, body) {
  // Only the real disposable archive lease. No directory rename, privilege,
  // executable modification, environment-based selector or production hook.
  assert(path.basename(canonical) === 'relai-mcp' && /^[a-f0-9]{64}$/.test(serviceSha256));
  const pin = exactPackageIdentity(canonical);
  const held = spawn('/usr/bin/python3',['-I','-B','-c',source,authority,canonical,serviceSha256],
    {env:{PATH:'/usr/bin:/bin',LC_ALL:'C'},stdio:['pipe','pipe','ignore']});
  const lines = createInterface({input:held.stdout,crlfDelay:Infinity});
  const output = lines[Symbol.asyncIterator]();
  let failure;
  held.on('error',error => { failure = error; });
  held.stdin.on('error',() => {});
  const closed = new Promise(resolve => held.once('close',(code,signal)=>resolve({code,signal})));
  const watchdog = setTimeout(() => held.kill('SIGKILL'),21_000);
  try {
    assert.equal((await output.next()).value,'ready','Cannot lease the exact disposable canonical executable.');
    assert.deepEqual(exactPackageIdentity(canonical),pin);
    // Use exactly the stock owner's native open flags; fail fast while only
    // the selected executable is inaccessible. This also starts kernel grace.
    const flags = fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK;
    await assert.rejects(async () => {
      const fd = await fs.promises.open(canonical,flags);
      await fd.close();
    }, {code:'EAGAIN'});
    const result = await body();
    held.stdin.end('release\n');
    assert.equal((await output.next()).value,'released','Disposable canonical owner lease was lost.');
    assert.deepEqual(await closed,{code:0,signal:null});
    assert(!failure);
    assert.deepEqual(exactPackageIdentity(canonical),pin,'A withheld test permanently changed the installed owner.');
    return result;
  } finally {
    held.stdin.end();
    if (held.exitCode === null && held.signalCode === null) held.kill('SIGKILL');
    await closed;
    clearTimeout(watchdog);
    lines.close();
  }
}

export async function verifyFiniteReadControl(canonical, helperSha) {
  const dir = path.dirname(canonical), executable = path.join(dir,'relai-mcp-read');
  const finitePin = exactPackageIdentity(executable);
  const receipt = JSON.parse(fs.readFileSync(path.join(dir,'manifest.json'),'utf8'));
  assert(receipt.binary === 'relai-mcp-read' && receipt.protocol === 6 && receipt.sha256 === helperSha
    && BigInt(receipt.size) === finitePin[6] && (finitePin[4] & 0o111n));
  assert.equal(createHash('sha256').update(fs.readFileSync(executable)).digest('hex'),helperSha);
  const data = Buffer.from('<title>Inert finite control</title>');
  const check = spawn(executable,[],{env:{PATH:'/usr/bin:/bin',LC_ALL:'C'},stdio:['pipe','pipe','ignore','pipe']});
  for (const stream of [check.stdin,check.stdio[3]]) stream.on('error',()=>{});
  let stdout='',failure;
  check.on('error',error => {failure=error;});
  check.stdout.setEncoding('utf8');
  check.stdout.on('data',chunk=>{
    stdout += chunk;
    if (stdout.length > 512) check.kill('SIGKILL');
  });
  const end = new Promise(resolve=>check.once('close',(code,signal)=>resolve({code,signal})));
  const timer = setTimeout(()=>check.kill('SIGKILL'),2500);
  try {
    check.stdin.end(JSON.stringify({version:6,mode:'probeReceipt',bodyBytes:data.length})+'\n');
    check.stdio[3].end(data);
    assert.deepEqual(await end,{code:0,signal:null},'Canonical lease also disabled the real finite helper.');
    assert(!failure && stdout.length <= 512);
    assert.deepEqual(JSON.parse(stdout),{version:6,mode:'probeReceipt',
      receipt:{responseBytes:data.length,title:'Inert finite control'}});
    assert.deepEqual(exactPackageIdentity(executable),finitePin);
  } finally { clearTimeout(timer); }
}
