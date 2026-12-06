import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { openSync, closeSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
const [tag,stock,before,after] = process.argv.slice(2);
for (const name of ['src/config.js','src/processEnvironment.js','src/stateLayout.js','package-lock.json']) {
  assert.deepEqual(readFileSync(join(tag,name)),readFileSync(join(stock,name)),name);
}
const { normalizeConfig } = await import(pathToFileURL(join(stock,'src/config.js')));
const cases = [
  ['named-file-explicit-slash',{auditLogPath:'~/audit.jsonl/'},true],
  ['home-and-array-tail',{stateDir:'~//suite/nested/../',auditLogPath:'~//'},true],
  ['default-audit-in-explicit-home-dir',{stateDir:'~/isolated/'},true],
  ['home-simplified-to-root',{stateDir:'~/../../../../../../../../../../../../../../'},false],
  ['normal-home-target',{stateDir:'~/clean/.',auditLogPath:'~/audit.jsonl'},false],
  ['plain-relative',{stateDir:'rel/data/../relai/',auditLogPath:'./audit.log'},false],
  ['literal-absolute',{stateDir:'/fixture/dir/../state/',auditLogPath:'/fixture/audit.jsonl/'},false],
  ['stock-defaults',{},false],
  ['absolute-root-tail-duplicates',{workspaces:{repo:{path:'/private',sourcePaths:['/\\','/','/sub/../\\','/opt','/opt/.','/opt\\','/opt/elsewhere']}}},true],
  ['all-backslash-relative-duplicates',{workspaces:{repo:{path:'/private',sourcePaths:['\\','\\\\','./\\','foo\\','foo','foo/other','./','../item','a/../../item']}}},true],
  ['root-first-spelling-survives',{workspaces:{repo:{sourcePaths:['/\\','/','/top','/top/./','/top/../','/top/a\\b']}}},true],
  ['uncanonical-first-spelling-survives',{workspaces:{repo:{path:'/tmp/r/a/../b/',sourcePaths:['/tmp/r/b/','/tmp/r/b\\','/tmp/r/c']}}},false],
  ['first-relative-spelling-survives',{workspaces:{one:{path:'./hello/there',sourcePaths:['hello/there/','hello/there\\','../hello','world/../../hello']}}},false],
  ['literal-backslash-inside-path-differs',{workspaces:{one:{path:'/top/a\\b',sourcePaths:['/top/a/b','/top/ab','/top/a\\b/']}}},false],
];
function capture(bin) {
  const result=spawnSync(resolve(bin),{input:cases.map(x=>JSON.stringify(x[1])).join('\n')+'\n',encoding:'utf8'});
  assert.equal(result.status,0,result.stderr);
  return result.stdout.trim().split('\n').map(x=>JSON.parse(x));
}
const actual=capture(after);const old=capture(before); assert.equal(actual.length,cases.length);
const equal=(a,b)=>{try{assert.deepEqual(a,b);return true;}catch{return false;}};
let corrected=0;
for (const [index,[name,input,difference]] of cases.entries()) {
  const wanted=normalizeConfig(input);
  assert.deepEqual(actual[index],wanted,name);
  assert.equal(!equal(old[index],wanted),difference,name+' before differential');
  assert.deepEqual(normalizeConfig(actual[index]),actual[index],name+' idempotence');
  corrected+=Number(difference);
  console.log(JSON.stringify({name,corrected:difference}));
}
const file=join(process.env.HOME,'audit.jsonl');
writeFileSync(file,'fixture\n',{flag:'wx',mode:0o600});
const bytes=readFileSync(file);const meta=statSync(file);
const tryAuditRead=(name)=>{const fd=openSync(name,'r');closeSync(fd);};
tryAuditRead(old[0].auditLogPath);
assert.throws(()=>tryAuditRead(actual[0].auditLogPath),{code:'ENOTDIR'});
assert.throws(()=>tryAuditRead(normalizeConfig(cases[0][1]).auditLogPath),{code:'ENOTDIR'});
assert.deepEqual(readFileSync(file),bytes);
const afterMeta=statSync(file);assert.equal(afterMeta.ino,meta.ino);assert.equal(afterMeta.mtimeMs,meta.mtimeMs);
console.log(JSON.stringify({comparisonCount:cases.length, corrected, idempotenceCount:cases.length,
  fileBehavior:'P27 opened a file when stock and patched path preserve explicit directory syntax; existing fixture unchanged'}));
