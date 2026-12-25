// Installed production MCP verification against one disposable WinForms
// process on a hosted Windows runner. No user applications are targeted.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {spawn,spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {setTimeout as delay} from 'node:timers/promises';
import {mcpBody,mcpHeaders,readMcpResponse} from '../helpers/http-mcp.mjs';

const EFFECTS = [
  'observe','screenshot','wait_for_change','wait_for_stable',
  'activate','set_value','move','click','double_click','right_click',
  'drag','scroll','type','key','hotkey'
];

async function until(check,ms=5000) {
  const end=Date.now()+ms;
  while (Date.now()<end) {
    const found=check();
    if (found) return found;
    await delay(50);
  }
  throw Error('The exact owned fixture state was not published.');
}
function state(file) {
  try {
    const [a,b,...rest]=fs.readFileSync(file,'utf8')
      .replace(/^\uFEFF/,'').split('\n');
    if (!/^\d+$/.test(a)||!/^\d+$/.test(b)) return null;
    return {clicks:Number(a),changes:Number(b),text:rest.join('\n').trimEnd()};
  } catch { return null; }
}
function field(observation,name) {
  assert.equal(observation.semanticAvailable,true,'Expected native UIA observation');
  const found=observation.elements.filter(e=>e.source==='uia'
    && (e.name===name||e.automationId===name)
    && typeof e.targetId==='string'&&e.targetId.length>0);
  assert.equal(found.length,1,'Unique semantic identity for '+name);
  return found[0].targetId;
}
function fixtureImage(exe) {
  const stat = fs.lstatSync(exe);
  assert(stat.isFile() && !stat.isSymbolicLink() && stat.nlink === 1 && stat.size > 0 && stat.size <= 1024 * 1024);
  return { exe, sha256: createHash('sha256').update(fs.readFileSync(exe)).digest('hex') };
}

function fixtureEnvironment(env) {
  return Object.fromEntries(Object.entries(env).filter(([key]) =>
    /^(SystemRoot|Windir|Path|TEMP|TMP|APPDATA|LOCALAPPDATA|USERPROFILE|ProgramFiles|ProgramFiles\(x86\)|PSModulePath)$/i.test(key)));
}

export function buildNativeOwnedForm(root, scratch) {
  const env = process.env;
  assert(process.platform === 'win32' && env.GITHUB_ACTIONS === 'true'
    && env.RUNNER_ENVIRONMENT === 'github-hosted' && env.GITHUB_REF === 'refs/heads/rust-port'
    && env.RELAI_NATIVE_INSTALLED_COMPUTER_TEST === '1'
    && scratch.startsWith(path.join(env.RUNNER_TEMP, 'relai-release-install-')));
  const exe = path.join(scratch, 'RelaiNativeOwnedFixture.exe');
  const builder = path.join(root, 'test', 'fixtures', 'build-native-effect-owned-form.ps1');
  assert(!fs.existsSync(exe));
  assert(fs.existsSync(builder));
  const shell = path.join(env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  const build = spawnSync(shell, [
    '-NoProfile', '-NonInteractive', '-File', builder, '-OutputPath', exe
  ], { cwd: root, env: fixtureEnvironment(env), windowsHide: true, stdio:'pipe', timeout: 30_000, maxBuffer: 256 * 1024 });
  assert(build.status === 0 && build.signal === null && !build.error, 'Owned native executable compilation failed.');
  return fixtureImage(exe);
}

export function assertNativeEffectReply(result,workspace,action,expectedError='') {
  const body=result?.structuredContent;
  assert.equal(result?.isError,Boolean(expectedError),'Installed '+action+' refusal');
  assert.equal(body?.ok,!expectedError,'Installed '+action+' outcome');
  if(expectedError) {
    // The approval refusal is a serialized policy error, not an action
    // result. Neither the requested workspace nor target data may leak.
    assert(body.errorCode===expectedError,'Installed '+action+' denial code');
    assert(result.content?.length>0 && result.content.every(item=>item.type==='text'));
    for(const key of ['workspace','image','capture','elements','window','observationId','semanticObservationId']) {
      assert(!Object.hasOwn(body,key),'Installed '+action+' denial payload');
    }
  } else {
    assert(body.workspace===workspace,'Installed '+action+' workspace');
    assert.equal(body.platform,'win32');
    assert.equal(body.action,action);
  }
  return body;
}

export async function verifyNativeInstalledComputer({scratch,port,token,workspace,built}) {
  const env=process.env;
  assert(process.platform==='win32'&&env.GITHUB_ACTIONS==='true'
    &&env.RUNNER_ENVIRONMENT==='github-hosted'
    &&env.GITHUB_REF==='refs/heads/rust-port'
    &&env.REL_AI_RELEASE_INSTALL_TEST==='1'
    &&env.REL_AI_INSTALLER_TEST_ISOLATED==='1'
    &&env.REL_AI_ALLOW_PRODUCTION_INSTALLER_TEST==='1');
  assert(scratch.startsWith(path.join(env.RUNNER_TEMP,'relai-release-install-'))
    &&/^[a-zA-Z0-9_-]{1,64}$/.test(workspace)
    &&Number.isSafeInteger(port)&&port>0&&port<=65535
    &&/^(?:[a-f0-9]{32}|[a-f0-9]{64})$/.test(token));
  const exe=path.join(scratch,'RelaiNativeOwnedFixture.exe');
  const ready=path.join(scratch,'owned-form-ready.txt');
  const trigger=path.join(scratch,'owned-form-change.txt');
  const statePath=path.join(scratch,'owned-form-state.txt');
  assert.deepEqual(fixtureImage(exe), built, 'Both installed phases must run the same executable built for this fixture.');
  const safeEnv=fixtureEnvironment(env);
  const child=spawn(exe,[ready,trigger,statePath],{cwd:scratch,windowsHide:false,env:safeEnv,stdio:'ignore'});
  const exit=new Promise(resolve=>{
    child.once('exit',(code,signal)=>resolve({code,signal}));
    child.once('error',error=>resolve({error:error.message}));
  });
  let id=5400;
  const proof=new Set();
  const name='RelAI owned native effect fixture';
  const base={windowTitle:name};
  async function call(action,args={},expectedError='') {
    assert.equal(child.exitCode,null,'Owned fixture exited unexpectedly');
    const response=await fetch('http://127.0.0.1:'+port+'/mcp',{
      method:'POST',redirect:'error',signal:AbortSignal.timeout(20000),
      headers:mcpHeaders('tools/call',{token,name:'relai_computer'}),
      body:mcpBody(++id,'tools/call',{name:'relai_computer',
        arguments:{workspace,action,app:exe,
          ...(['approve_app','revoke_app'].includes(action) ? {} : base),...args}})
    });
    assert.equal(response.status,200,'Installed '+action+' HTTP authentication or routing');
    const rpc=await readMcpResponse(response);
    assert(rpc?.jsonrpc==='2.0'&&rpc.id===id&&!Object.hasOwn(rpc,'error'));
    const result=rpc.result;
    const body=assertNativeEffectReply(result,workspace,action,expectedError);
    if(expectedError) return {body,result};
    if(EFFECTS.includes(action)) proof.add(action);
    return {body,result};
  }
  try {
    const windowId=await until(()=>{
      try {
        const x=fs.readFileSync(ready,'utf8').replace(/^\uFEFF/,'').trim();
        return /^\d+$/.test(x)?x:null;
      } catch{return null;}
    },8000);
    const scoped={windowId};
    await until(()=>state(statePath));
    await call('screenshot',scoped,'COMPUTER_APP_APPROVAL_REQUIRED');
    const {body:approval}=await call('approve_app');
    assert.equal(approval.approved,true);
    try {
      let {body:observed}=await call('observe',{
        ...scoped,perception:'semantic',maxElements:160
      });
      const button=field(observed,'NativeEffectButton');
      let editor=field(observed,'NativeEffectEditor');
      assert.equal(observed.window?.title,name);
      const {body:photo,result:photoWire}=await call('screenshot',{
        ...scoped,profile:'detail',forceImage:true
      });
      const capture=photo.capture;
      assert.equal(capture?.targetIdentity?.executablePath?.toLowerCase(),exe.toLowerCase());
      assert.equal(capture?.targetIdentity?.title,name);
      assert([capture.originX,capture.originY,capture.windowWidth,capture.windowHeight]
        .every(Number.isSafeInteger));
      assert(capture.windowWidth>=400&&capture.windowHeight>=250);
      assert(photo.observationId&&photoWire.content.some(x=>x.type==='image'));
      const {body:stable}=await call('wait_for_stable',{
        ...scoped,timeoutMs:5000,pollMs:125,stableMs:400
      });
      assert.equal(stable.stable,true);
      const last=photo.observationId;
      const timer=setTimeout(()=>fs.writeFileSync(trigger,'owned change'),500);
      try {
        const {body:changed}=await call('wait_for_change',{
          ...scoped,previousObservationId:last,timeoutMs:5000,pollMs:125
        });
        assert(changed.observationId&&changed.observationId!==last);
      } finally {clearTimeout(timer);}
      await until(()=>state(statePath)?.changes>=1);
      const before=state(statePath)?.clicks||0;
      const {body:activated}=await call('activate',{
        ...scoped,semanticObservationId:observed.semanticObservationId,targetId:button
      });
      assert.equal(activated.executed,true);
      await until(()=>state(statePath)?.clicks>before);
      const back={x:capture.originX+270,y:capture.originY+145};
      const editorPoint={x:capture.originX+90,y:capture.originY+58};
      const pointer=[
        ['move',back],['click',back],['double_click',back],
        ['right_click',back],['drag',{...back,toX:back.x+12,toY:back.y+10}],
        ['scroll',{...back,direction:'down',distance:200}],
        ['click',editorPoint]
      ];
      for (const [action,points] of pointer) {
        const {body}=await call(action,{...scoped,...points});
        assert.equal(body.executed,true,'Installed native '+action+' acknowledged');
      }
      const {body:typed}=await call('type',{...scoped,text:' Rust-type'});
      assert.equal(typed.executed,true);
      const {body:keyed}=await call('key',{...scoped,key:'F13'});
      assert.equal(keyed.executed,true);
      const {body:hotkey}=await call('hotkey',{...scoped,keys:['Control','a']});
      assert.equal(hotkey.executed,true);
      await until(()=>state(statePath)?.text.includes('Rust-type'));
      // Refresh UIA identity after changed text; no stale target reuse.
      ({body:observed}=await call('observe',{
        ...scoped,perception:'semantic',maxElements:160
      }));
      editor=field(observed,'NativeEffectEditor');
      const {body:set}=await call('set_value',{
        ...scoped,semanticObservationId:observed.semanticObservationId,
        targetId:editor,value:'Rust-owned ValuePattern'
      });
      assert.equal(set.executed,true);
      await until(()=>state(statePath)?.text.includes('Rust-owned ValuePattern'));
    } finally {
      const {body:revoked}=await call('revoke_app');
      assert.equal(revoked.approved,false);
    }
    await call('observe',scoped,'COMPUTER_APP_APPROVAL_REQUIRED');
    assert.equal(proof.size,EFFECTS.length,
      'All 15 effects must use the actual installed Rust production route');
    return {verified:[...proof].sort(),osInput:true};
  } finally {
    if(child.pid&&child.exitCode===null) child.kill();
    await Promise.race([exit,delay(2500)]);
    if(child.pid&&child.exitCode===null) child.kill('SIGKILL');
  }
}
