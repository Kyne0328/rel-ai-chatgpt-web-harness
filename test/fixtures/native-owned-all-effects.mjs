// Installed production MCP verification against one disposable WinForms
// process on a hosted Windows runner. No user applications are targeted.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {spawn,spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {setTimeout as delay} from 'node:timers/promises';
import {mcpBody,mcpHeaders,readMcpResponse} from '../helpers/http-mcp.mjs';

// Keep the stock fixtures on their existing synthetic token shape. Only the
// exact hosted Native Portable proof may reuse its generated bearer.
export function isInstalledFixtureBearer(token, env, nativeTargetsOnly) {
  if (typeof token !== 'string') return false;
  if (/^(?:[a-f0-9]{32}|[a-f0-9]{64})$/.test(token)) return true;
  const repo = 'Kyne0328/rel-ai-chatgpt-web-harness';
  return nativeTargetsOnly === true
    && env.RELAI_NATIVE_PORTABLE_FRESH_BEARER === '1'
    && env.RELAI_NATIVE_INSTALLED_COMPUTER_TEST === '1'
    && env.GITHUB_ACTIONS === 'true' && env.RUNNER_OS === 'Windows'
    && env.RUNNER_ENVIRONMENT === 'github-hosted' && env.GITHUB_REPOSITORY === repo
    && env.GITHUB_REF === 'refs/heads/rust-port' && env.GITHUB_EVENT_NAME === 'push'
    && env.GITHUB_WORKFLOW_REF === repo + '/.github/workflows/rust-native-desktop-windows-portable.yml@refs/heads/rust-port'
    && token === env.RELAI_NATIVE_INSTALLED_TOKEN
    && token.length === 43 && /^[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$/.test(token);
}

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

export async function verifyNativeInstalledComputer({scratch,port,token,workspace,built},probe) {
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
    &&isInstalledFixtureBearer(token,env,true));
  const exe=path.join(scratch,'RelaiNativeOwnedFixture.exe');
  const ready=path.join(scratch,'owned-form-ready.txt');
  const trigger=path.join(scratch,'owned-form-change.txt');
  const statePath=path.join(scratch,'owned-form-state.txt');
  probe.phase='effects-identity'; probe.category='identity';
  assert.deepEqual(fixtureImage(exe), built, 'Both installed phases must run the same executable built for this fixture.');
  const safeEnv=fixtureEnvironment(env);
  probe.phase='effects-spawn'; probe.category='start';
  const child=spawn(exe,[ready,trigger,statePath],{cwd:scratch,windowsHide:false,env:safeEnv,stdio:'ignore'});
  const exit=new Promise(resolve=>{
    child.once('exit',(code,signal)=>resolve({code,signal}));
    child.once('error',()=>resolve({error:true}));
  });
  let id=5400;
  const proof=new Set();
  const name='RelAI owned native effect fixture';
  const base={windowTitle:name};
  async function call(action,args={},expectedError='',phase=action) {
    probe.phase='effects-'+phase;
    probe.category='child-exit';
    // Revoke is a policy change for the fixture identity, not an input.
    // A child exiting during the effect must not prevent that one cleanup call.
    if(action!=='revoke_app') assert(child.pid && child.exitCode===null && child.signalCode===null && !child.killed);
    probe.category='request';
    const signal=AbortSignal.timeout(20000);
    let rpc;
    try {
      const response=await fetch('http://127.0.0.1:'+port+'/mcp',{
        method:'POST',redirect:'error',signal,
        headers:mcpHeaders('tools/call',{token,name:'relai_computer'}),
        body:mcpBody(++id,'tools/call',{name:'relai_computer',
          arguments:{workspace,action,app:exe,
            ...(['approve_app','revoke_app'].includes(action) ? {} : base),...args}})
      });
      probe.category=[401,403].includes(response.status)?'http-auth':'http-status';
      assert.equal(response.status,200,'Installed '+action+' HTTP authentication or routing');
      probe.category='rpc';
      rpc=await readMcpResponse(response);
    } catch (error) {
      if(signal.aborted) probe.category=probe.category==='rpc'?'reply-deadline':'deadline';
      throw error;
    }
    assert(rpc?.jsonrpc==='2.0'&&rpc.id===id&&!Object.hasOwn(rpc,'error'));
    const result=rpc.result;
    probe.category=result?.isError!==Boolean(expectedError) ? probe.toolFailure(result?.structuredContent)
      : expectedError?'denial-payload':'reply-shape';
    const body=assertNativeEffectReply(result,workspace,action,expectedError);
    if(expectedError) return {body,result};
    if(EFFECTS.includes(action)) proof.add(action);
    return {body,result};
  }
  try {
    assert(child.pid,'Owned fixture could not be started.');
    probe.phase='effects-ready'; probe.category='ready-record';
    const windowId=await until(()=>{
      try {
        const x=fs.readFileSync(ready,'utf8').replace(/^\uFEFF/,'').trim();
        return /^\d+$/.test(x)?x:null;
      } catch{return null;}
    },8000);
    const scoped={windowId};
    probe.phase='effects-state'; probe.category='state';
    await until(()=>state(statePath));
    await call('screenshot',scoped,'COMPUTER_APP_APPROVAL_REQUIRED','unapproved');
    try {
      const {body:approval}=await call('approve_app');
      assert.equal(approval.approved,true);
      let {body:observed}=await call('observe',{
        ...scoped,perception:'semantic',maxElements:160
      });
      probe.category='observation';
      const button=field(observed,'NativeEffectButton');
      let editor=field(observed,'NativeEffectEditor');
      assert.equal(observed.window?.title,name);
      const {body:photo,result:photoWire}=await call('screenshot',{
        ...scoped,profile:'detail',forceImage:true
      });
      probe.category='geometry';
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
      let triggerFailed=false;
      const timer=setTimeout(()=>{
        try { fs.writeFileSync(trigger,'owned change'); }
        catch { triggerFailed=true; probe.category='state'; probe.remember(); }
      },500);
      try {
        const {body:changed}=await call('wait_for_change',{
          ...scoped,previousObservationId:last,timeoutMs:5000,pollMs:125
        });
        assert(changed.observationId&&changed.observationId!==last);
      } finally {clearTimeout(timer);}
      probe.category='state';
      assert(!triggerFailed);
      await until(()=>state(statePath)?.changes>=1);
      const before=state(statePath)?.clicks||0;
      const {body:activated}=await call('activate',{
        ...scoped,semanticObservationId:observed.semanticObservationId,targetId:button
      });
      assert.equal(activated.executed,true);
      probe.category='state';
      await until(()=>state(statePath)?.clicks>before);
      const back={x:capture.originX+270,y:capture.originY+145};
      // Reuse the existing editor click and the detail screenshot. The
      // earlier click stays display-local. This one must map exactly once.
      const editorPoint={observationId:photo.observationId,x:90,y:58};
      const pointer=[
        ['move',back],['click',back],['double_click',back],
        ['right_click',back],['drag',{...back,toX:back.x+12,toY:back.y+10}],
        ['scroll',{...back,direction:'down',distance:200}],
        ['click',editorPoint]
      ];
      for (const [action,points] of pointer) {
        const {body}=await call(action,{...scoped,...points},'',points===editorPoint?'editor-click':action);
        assert.equal(body.executed,true,'Installed native '+action+' acknowledged');
        if(points===editorPoint) {
          probe.category='geometry';
          assert.equal(body.observationId,photo.observationId);
          assert.equal(body.displayId,capture.displayId);
          assert.equal(body.x,capture.originX+editorPoint.x);
          assert.equal(body.y,capture.originY+editorPoint.y);
        }
      }
      const {body:typed}=await call('type',{...scoped,text:' Rust-type'});
      assert.equal(typed.executed,true);
      const {body:keyed}=await call('key',{...scoped,key:'F13'});
      assert.equal(keyed.executed,true);
      const {body:hotkey}=await call('hotkey',{...scoped,keys:['Control','a']});
      assert.equal(hotkey.executed,true);
      probe.category='state';
      await until(()=>state(statePath)?.text.includes('Rust-type'));
      // Refresh UIA identity after changed text; no stale target reuse.
      ({body:observed}=await call('observe',{
        ...scoped,perception:'semantic',maxElements:160
      },'','refresh'));
      probe.category='observation';
      editor=field(observed,'NativeEffectEditor');
      const {body:set}=await call('set_value',{
        ...scoped,semanticObservationId:observed.semanticObservationId,
        targetId:editor,value:'Rust-owned ValuePattern'
      });
      assert.equal(set.executed,true);
      probe.category='state';
      await until(()=>state(statePath)?.text.includes('Rust-owned ValuePattern'));
    } catch (error) {
      probe.remember();
      throw error;
    } finally {
      probe.revoke='failed';
      const {body:revoked}=await call('revoke_app');
      assert.equal(revoked.approved,false);
      probe.revoke='verified';
    }
    await call('observe',scoped,'COMPUTER_APP_APPROVAL_REQUIRED','revoked');
    probe.phase='effects-proof'; probe.category='reply-shape';
    assert.equal(proof.size,EFFECTS.length,
      'All 15 effects must use the actual installed Rust production route');
    return {verified:[...proof].sort(),osInput:true};
  } catch (error) {
    probe.remember();
    throw error;
  } finally {
    probe.phase='effects-cleanup'; probe.category='cleanup'; probe.cleanup='failed';
    if(child.pid&&child.exitCode===null&&child.signalCode===null) child.kill();
    const ended=await Promise.race([exit,delay(2500).then(()=>null)]);
    if(!ended) {
      probe.cleanup='timeout';
      if(child.pid&&child.exitCode===null&&child.signalCode===null) child.kill('SIGKILL');
    }
    assert(ended && !ended.error && (ended.code!==null || ended.signal!==null),'Owned fixture exit not confirmed.');
    probe.cleanup='verified';
  }
}
